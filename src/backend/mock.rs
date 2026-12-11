//! In-memory demo backend (`--demo`).
//!
//! Behaves like a small Hyper-V host so the whole interface can be explored,
//! screenshotted and tested on any machine without touching real VMs.

use super::{Action, Backend, Error, Progress, ProgressFn, Result};
use crate::console::{Console, Request, Waker};
use crate::model::*;
use crate::util::{GB, MB, now_unix};
use serde_json::{Value, json};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const NO_WINDOWS: &str = "No Windows installation was found on the virtual machine's disks. Driver installation supports Windows guests with unencrypted system disks; install Windows first, or suspend BitLocker in the guest.";

struct DemoVm {
    summary: VmSummary,
    details: VmDetails,
    /// When the VM last started; drives the uptime counter.
    started: Option<Instant>,
    /// Baseline CPU load while running, percent.
    load: f32,
    /// A freshly created VM has an empty disk until an OS is installed.
    has_os: bool,
}

struct State {
    vms: Vec<DemoVm>,
    switches: Vec<VSwitch>,
    host: HostInfo,
    next_id: u32,
    mounted: Vec<String>,
    /// Disks created on their own, whether or not a VM uses them.
    vhds: Vec<VhdInfo>,
}

pub struct DemoBackend {
    state: Mutex<State>,
    epoch: Instant,
    /// Scales simulated delays; 0 makes every action instant (tests).
    pace: f32,
}

fn guid(n: u32) -> String {
    format!("{:08x}-5e7e-4c0d-9a11-{:012x}", 0x5ca1_ab1e_u32.wrapping_add(n), n)
}

fn integration_services() -> Vec<IntegrationService> {
    [
        ("Guest Service Interface", "6C09BB55-D683-4DA0-8931-C9BF705F6480", false),
        ("Heartbeat", "84EAAE65-2F2E-45F5-9BB5-0E857DC8EB47", true),
        ("Key-Value Pair Exchange", "2A34B1C2-FD73-4043-8A5B-DD2159BC743F", true),
        ("Shutdown", "9F8233AC-BE49-4C79-8EE3-E7E1985B2077", true),
        ("Time Synchronization", "2497F4DE-E9FA-4204-80E4-4B75C46419C0", true),
        ("VSS", "5CED1297-4598-4915-A5FC-AD21BB4D02A4", true),
    ]
    .into_iter()
    .map(|(name, id, enabled)| IntegrationService {
        id: format!("Microsoft:{id}"),
        name: name.to_owned(),
        enabled,
        status: if enabled { "OK".into() } else { String::new() },
    })
    .collect()
}

struct Seed {
    name: &'static str,
    state: VmState,
    cpus: u32,
    memory_gb: u64,
    disk_gb: u64,
    load: f32,
    linux: bool,
    notes: &'static str,
}

impl State {
    fn new() -> Self {
        let host = HostInfo {
            computer_name: "DEMO-HOST".into(),
            os_caption: "Microsoft Windows 11 Pro".into(),
            os_build: "26100".into(),
            is_admin: true,
            is_hyperv_admin: true,
            module_available: true,
            accessible: true,
            error: String::new(),
            logical_processors: 24,
            memory_capacity: 64 * GB,
            memory_available: 31 * GB,
            default_vm_path: r"C:\Hyper-V".into(),
            default_vhd_path: r"C:\Hyper-V\Virtual Hard Disks".into(),
            enhanced_session_mode: true,
            numa_spanning: true,
            culture: "en-US".into(),
            time_zone: "UTC".into(),
        };
        let switches = vec![
            VSwitch {
                id: guid(9001),
                name: "Default Switch".into(),
                kind: SwitchKind::Internal,
                net_adapter: String::new(),
                allow_management_os: true,
                notes: "NAT network shared with this computer".into(),
                managed_by: "Windows".into(),
            },
            VSwitch {
                id: guid(9002),
                name: "LAN Bridge".into(),
                kind: SwitchKind::External,
                net_adapter: "Intel(R) Ethernet Controller I226-V".into(),
                allow_management_os: true,
                notes: String::new(),
                managed_by: String::new(),
            },
            VSwitch {
                id: guid(9003),
                name: "Isolated Lab".into(),
                kind: SwitchKind::Private,
                net_adapter: String::new(),
                allow_management_os: false,
                notes: String::new(),
                managed_by: String::new(),
            },
            VSwitch {
                id: guid(9004),
                name: "Web tier".into(),
                kind: SwitchKind::Private,
                net_adapter: String::new(),
                allow_management_os: false,
                notes: notes_with_folder("", "Lab/Web"),
                managed_by: String::new(),
            },
            // What the Windows Subsystem for Linux makes for itself.
            VSwitch {
                id: guid(9005),
                name: "WSL (Hyper-V firewall)".into(),
                kind: SwitchKind::Internal,
                net_adapter: String::new(),
                allow_management_os: true,
                notes: String::new(),
                managed_by: "WSL".into(),
            },
        ];
        let seeds = [
            Seed { name: "TestOne/Test", state: VmState::Running, cpus: 4, memory_gb: 8, disk_gb: 127, load: 12.0, linux: false, notes: "Windows 11 test bench" },
            Seed { name: "TestOne/TestTwo", state: VmState::Off, cpus: 2, memory_gb: 4, disk_gb: 64, load: 5.0, linux: false, notes: "" },
            Seed { name: "Lab/Web/Frontend", state: VmState::Running, cpus: 2, memory_gb: 2, disk_gb: 32, load: 22.0, linux: true, notes: "nginx + node" },
            Seed { name: "Lab/Web/Backend", state: VmState::Running, cpus: 4, memory_gb: 8, disk_gb: 64, load: 41.0, linux: true, notes: "" },
            Seed { name: "Lab/Database", state: VmState::Paused, cpus: 8, memory_gb: 16, disk_gb: 256, load: 9.0, linux: true, notes: "PostgreSQL 17" },
            Seed { name: "Lab/Domain Controller", state: VmState::Saved, cpus: 2, memory_gb: 4, disk_gb: 80, load: 3.0, linux: false, notes: "" },
            Seed { name: "Games/Windows 11 Gaming", state: VmState::Off, cpus: 12, memory_gb: 16, disk_gb: 512, load: 35.0, linux: false, notes: "GPU accelerated" },
            Seed { name: "Ubuntu 24.04", state: VmState::Running, cpus: 4, memory_gb: 4, disk_gb: 64, load: 7.0, linux: true, notes: "" },
            Seed { name: "Windows Server 2025", state: VmState::Off, cpus: 4, memory_gb: 8, disk_gb: 127, load: 6.0, linux: false, notes: "" },
        ];
        let now = now_unix();
        let mut vms = Vec::new();
        for (i, seed) in seeds.iter().enumerate() {
            let n = i as u32 + 1;
            let id = guid(n);
            let dir = format!(r"C:\Hyper-V\{}", seed.name.replace('/', "\\"));
            let leaf = crate::folders::leaf(seed.name);
            let vhd_path = format!(r"{dir}\Virtual Hard Disks\{leaf}.vhdx");
            let running = seed.state == VmState::Running;
            let active = seed.state.is_active();
            let summary = VmSummary {
                id: id.clone(),
                name: seed.name.to_owned(),
                state: seed.state,
                status: if active { "Operating normally".into() } else { String::new() },
                cpu_usage: 0,
                memory_assigned: if active { seed.memory_gb * GB } else { 0 },
                memory_demand: if active { seed.memory_gb * GB * 6 / 10 } else { 0 },
                memory_startup: seed.memory_gb * GB,
                dynamic_memory: i % 2 == 0,
                uptime_secs: 0,
                generation: 2,
                version: "12.0".into(),
                processor_count: seed.cpus,
                notes: seed.notes.to_owned(),
                heartbeat: if running { "OkApplicationsHealthy".into() } else { String::new() },
                ip_addresses: if running { vec![format!("172.24.{}.{}", 16 + n, 10 + n)] } else { vec![] },
                created: now - 86_400 * (20 + 9 * n as i64),
                has_checkpoints: i == 0 || i == 4,
                // The simulated guest has one kind of session only.
                enhanced_session: EnhancedSession::Unknown,
            };
            let mut checkpoints = Vec::new();
            let mut current = String::new();
            if i == 0 {
                let a = guid(700);
                let b = guid(701);
                let c = guid(702);
                checkpoints.push(Checkpoint { id: a.clone(), name: "Clean install".into(), parent_id: String::new(), created: now - 86_400 * 14, kind: "Standard".into() });
                checkpoints.push(Checkpoint { id: b.clone(), name: "Before driver update".into(), parent_id: a.clone(), created: now - 86_400 * 3, kind: "Standard".into() });
                checkpoints.push(Checkpoint { id: c, name: "Experiment".into(), parent_id: a, created: now - 86_400 * 6, kind: "Production".into() });
                current = b;
            } else if i == 4 {
                let a = guid(710);
                checkpoints.push(Checkpoint { id: a.clone(), name: "Schema v12".into(), parent_id: String::new(), created: now - 3600 * 30, kind: "Production".into() });
                current = a;
            }
            let gaming = seed.name.starts_with("Games/");
            let details = VmDetails {
                id: id.clone(),
                generation: 2,
                path: dir.clone(),
                config_location: dir.clone(),
                snapshot_location: dir.clone(),
                smart_paging_path: dir.clone(),
                general: GeneralSettings {
                    notes: seed.notes.to_owned(),
                    automatic_start_action: "StartIfRunning".into(),
                    automatic_start_delay: 0,
                    automatic_stop_action: if gaming { "ShutDown".into() } else { "Save".into() },
                    checkpoint_type: "Production".into(),
                    automatic_checkpoints: false,
                },
                processor: ProcessorSettings {
                    count: seed.cpus,
                    nested_virtualization: false,
                    reserve: 0,
                    maximum: 100,
                    relative_weight: 100,
                    compatibility_for_migration: false,
                },
                memory: MemorySettings {
                    startup: seed.memory_gb * GB,
                    dynamic: summary.dynamic_memory,
                    minimum: 512 * MB,
                    maximum: (seed.memory_gb * 2).max(8) * GB,
                    buffer: 20,
                    priority: 50,
                },
                firmware: FirmwareSettings {
                    secure_boot: true,
                    secure_boot_template: if seed.linux { "MicrosoftUEFICertificateAuthority".into() } else { "MicrosoftWindows".into() },
                    boot_order: vec![
                        BootEntry { kind: "File".into(), description: if seed.linux { "ubuntu".into() } else { "Windows Boot Manager".into() } },
                        BootEntry { kind: "Drive".into(), description: format!("Hard drive - {leaf}.vhdx (SCSI 0:0)") },
                        BootEntry { kind: "Drive".into(), description: "DVD drive (SCSI 0:1)".into() },
                        BootEntry { kind: "Network".into(), description: "Network adapter - Network Adapter".into() },
                    ],
                },
                security: SecuritySettings { tpm_enabled: !seed.linux, shielded: false, encrypt_state: false },
                scsi_controllers: 1,
                disks: vec![DiskDrive {
                    slot: DriveSlot { controller_type: "SCSI".into(), controller_number: 0, controller_location: 0 },
                    path: vhd_path.clone(),
                    disk_number: None,
                    vhd: Some(VhdInfo {
                        path: vhd_path,
                        format: "VHDX".into(),
                        kind: "Dynamic".into(),
                        size: seed.disk_gb * GB,
                        file_size: seed.disk_gb * GB * (18 + 7 * n as u64 % 40) / 100,
                        minimum_size: seed.disk_gb * GB / 3,
                        parent_path: String::new(),
                        attached: active,
                        fragmentation: 4 + n * 3 % 17,
                    }),
                }],
                dvds: vec![DvdDrive {
                    slot: DriveSlot { controller_type: "SCSI".into(), controller_number: 0, controller_location: 1 },
                    path: if i == 1 { r"C:\ISO\Win11_24H2_English_x64.iso".into() } else { String::new() },
                }],
                nics: vec![Nic {
                    id: format!("Microsoft:{id}\\{}", guid(5000 + n)),
                    name: "Network Adapter".into(),
                    switch_name: if i == 4 { "Isolated Lab".into() } else { "Default Switch".into() },
                    mac_address: format!("00155D01{:02X}{:02X}", 0x20 + n, n),
                    dynamic_mac: true,
                    mac_spoofing: false,
                    vlan_id: if i == 3 { Some(20) } else { None },
                    ip_addresses: summary.ip_addresses.clone(),
                    status: if active { "Ok".into() } else { String::new() },
                    legacy: false,
                }],
                integration_services: integration_services(),
                checkpoints,
                current_checkpoint_id: current,
                gpu: GpuState {
                    adapters: if gaming {
                        vec![GpuAdapter { instance_path: demo_gpus()[0].instance_path.clone(), max_vram: 1_000_000_000 }]
                    } else {
                        vec![]
                    },
                    guest_controlled_cache_types: gaming,
                    low_mmio: if gaming { GB } else { 128 * MB },
                    high_mmio: if gaming { 32 * GB } else { 512 * MB },
                },
            };
            vms.push(DemoVm {
                summary,
                details,
                started: active.then(|| Instant::now() - Duration::from_secs(3600 * (3 + 11 * n as u64))),
                load: seed.load,
                has_os: true,
            });
        }
        Self {
            vms,
            switches,
            host,
            next_id: 100,
            mounted: Vec::new(),
            vhds: Vec::new(),
        }
    }

    /// Adds a VM described by `spec` and returns its ID.
    fn create_vm(&mut self, spec: &NewVmSpec) -> String {
        self.next_id += 1;
        let n = self.next_id;
        let id = guid(n);
        let leaf = crate::folders::leaf(&spec.name);
        let base = if spec.base_path.is_empty() { self.host.default_vm_path.clone() } else { spec.base_path.clone() };
        let dir = format!(r"{base}\{}", spec.name.replace('/', "\\"));
        let mut disks = Vec::new();
        let slot = |loc| DriveSlot { controller_type: "SCSI".into(), controller_number: 0, controller_location: loc };
        match &spec.disk {
            NewDisk::Create { size } => {
                let path = format!(r"{dir}\Virtual Hard Disks\{leaf}.vhdx");
                disks.push(DiskDrive {
                    slot: slot(0),
                    path: path.clone(),
                    disk_number: None,
                    vhd: Some(VhdInfo { path, format: "VHDX".into(), kind: "Dynamic".into(), size: *size, file_size: 4 * MB, ..Default::default() }),
                });
            }
            NewDisk::Existing { path } => disks.push(DiskDrive {
                slot: slot(0),
                path: path.clone(),
                disk_number: None,
                vhd: Some(VhdInfo { path: path.clone(), format: "VHDX".into(), kind: "Dynamic".into(), size: 127 * GB, file_size: 20 * GB, ..Default::default() }),
            }),
            NewDisk::None => {}
        }
        let mut boot_order = Vec::new();
        let mut dvds = Vec::new();
        if !spec.iso_path.is_empty() {
            dvds.push(DvdDrive { slot: slot(1), path: spec.iso_path.clone() });
            boot_order.push(BootEntry { kind: "Drive".into(), description: format!("DVD drive - {} (SCSI 0:1)", crate::util::file_name(&spec.iso_path)) });
        }
        if let Some(unattend) = &spec.unattend {
            let kind = if unattend.os == UnattendOs::Ubuntu { "Ubuntu" } else { "Windows" };
            dvds.push(DvdDrive { slot: slot(2), path: format!(r"{dir}\SuperV-Setup-{kind}.iso") });
        }
        if !disks.is_empty() {
            boot_order.push(BootEntry { kind: "Drive".into(), description: format!("Hard drive - {leaf}.vhdx (SCSI 0:0)") });
        }
        boot_order.push(BootEntry { kind: "Network".into(), description: "Network adapter - Network Adapter".into() });
        let details = VmDetails {
            id: id.clone(),
            generation: spec.generation,
            path: dir.clone(),
            config_location: dir.clone(),
            snapshot_location: dir.clone(),
            smart_paging_path: dir,
            general: GeneralSettings {
                automatic_start_action: "StartIfRunning".into(),
                automatic_stop_action: "Save".into(),
                checkpoint_type: "Production".into(),
                automatic_checkpoints: spec.automatic_checkpoints,
                ..Default::default()
            },
            processor: ProcessorSettings { count: spec.processor_count, nested_virtualization: spec.nested_virtualization, maximum: 100, relative_weight: 100, ..Default::default() },
            memory: MemorySettings { startup: spec.memory_startup, dynamic: spec.dynamic_memory, minimum: 512 * MB, maximum: 1024 * GB, buffer: 20, priority: 50 },
            firmware: FirmwareSettings { secure_boot: spec.secure_boot && spec.generation == 2, secure_boot_template: spec.secure_boot_template.clone(), boot_order },
            security: SecuritySettings { tpm_enabled: spec.tpm, ..Default::default() },
            scsi_controllers: 1,
            disks,
            dvds,
            nics: vec![Nic {
                id: format!("Microsoft:{id}\\{}", guid(5000 + n)),
                name: "Network Adapter".into(),
                switch_name: spec.switch_name.clone(),
                mac_address: format!("00155D02{:02X}{:02X}", n % 256, (n * 7) % 256),
                dynamic_mac: true,
                ..Default::default()
            }],
            integration_services: integration_services(),
            gpu: GpuState { low_mmio: 128 * MB, high_mmio: 512 * MB, ..Default::default() },
            ..Default::default()
        };
        let summary = VmSummary {
            id: id.clone(),
            name: spec.name.clone(),
            state: VmState::Off,
            generation: spec.generation,
            version: "12.0".into(),
            processor_count: spec.processor_count,
            memory_startup: spec.memory_startup,
            dynamic_memory: spec.dynamic_memory,
            created: now_unix(),
            ..Default::default()
        };
        let mut vm = DemoVm { summary, details, started: None, load: 15.0, has_os: false };
        if spec.start_after_creation {
            vm.set_state(VmState::Running);
        }
        self.vms.push(vm);
        id
    }

    /// Why a virtual machine called `vm_name` may not use this switch, if
    /// the switch belongs to a folder the machine is not in.
    fn check_switch_scope(&self, switch_name: &str, vm_name: &str) -> Result<()> {
        let folder = crate::folders::folder_of(vm_name);
        match self.switches.iter().find(|s| s.name == switch_name) {
            Some(switch) if !switch.usable_in(&folder) => Err(Error::new(format!(
                "The switch '{switch_name}' belongs to the folder '{}' and can only be used by virtual machines inside it.",
                switch.folder()
            ))),
            _ => Ok(()),
        }
    }

    /// Disconnects a virtual machine from the switches of folders it is no
    /// longer in, and says which those were.
    fn enforce_switch_scope(&mut self, id: &str) -> Vec<String> {
        let Some(index) = self.vms.iter().position(|v| v.summary.id == id) else {
            return Vec::new();
        };
        let folder = crate::folders::folder_of(&self.vms[index].summary.name);
        let mut cut = Vec::new();
        for nic in &mut self.vms[index].details.nics {
            let out_of_scope = self
                .switches
                .iter()
                .any(|s| s.name == nic.switch_name && !s.usable_in(&folder));
            if out_of_scope {
                cut.push(std::mem::take(&mut nic.switch_name));
            }
        }
        cut
    }

    fn vm(&mut self, id: &str) -> Result<&mut DemoVm> {
        self.vms
            .iter_mut()
            .find(|v| v.summary.id == id)
            .ok_or_else(|| Error::new("The virtual machine no longer exists."))
    }
}

fn demo_gpus() -> Vec<HostGpu> {
    vec![
        HostGpu {
            name: "NVIDIA GeForce RTX 4070 Ti".into(),
            vendor: "NVIDIA".into(),
            driver_version: "32.0.15.6614".into(),
            vram: 12 * GB,
            pnp_device_id: r"PCI\VEN_10DE&DEV_2782&SUBSYS_88A81043&REV_A1\4&1C3D25BB&0&0008".into(),
            instance_path: r"\\?\PCI#VEN_10DE&DEV_2782&SUBSYS_88A81043&REV_A1#4&1c3d25bb&0&0008#{064092b3-625e-43bf-9eb5-dc845897dd59}\GPUPARAV".into(),
            partitionable: true,
        },
        HostGpu {
            name: "AMD Radeon(TM) Graphics".into(),
            vendor: "Advanced Micro Devices, Inc.".into(),
            driver_version: "32.0.21042.62".into(),
            vram: 512 * MB,
            pnp_device_id: r"PCI\VEN_1002&DEV_164E&SUBSYS_88771043&REV_C1\4&2D78AB8F&0&0041".into(),
            instance_path: r"\\?\PCI#VEN_1002&DEV_164E&SUBSYS_88771043&REV_C1#4&2d78ab8f&0&0041#{064092b3-625e-43bf-9eb5-dc845897dd59}\GPUPARAV".into(),
            partitionable: true,
        },
    ]
}

impl DemoVm {
    fn set_state(&mut self, state: VmState) {
        let was_active = self.summary.state.is_active();
        self.summary.state = state;
        let active = state.is_active();
        if active && !was_active {
            self.started = Some(Instant::now());
        }
        if !active {
            self.started = None;
        }
        self.summary.status = if active { "Operating normally".into() } else { String::new() };
        self.summary.memory_assigned = if active { self.details.memory.startup } else { 0 };
        self.summary.memory_demand = self.summary.memory_assigned * 6 / 10;
        let running = state == VmState::Running;
        self.summary.heartbeat = if running { "OkApplicationsHealthy".into() } else { String::new() };
        if running && self.summary.ip_addresses.is_empty() {
            self.summary.ip_addresses = vec!["172.24.30.42".into()];
        } else if !active {
            self.summary.ip_addresses.clear();
        }
        for nic in &mut self.details.nics {
            nic.ip_addresses = self.summary.ip_addresses.clone();
            nic.status = if active { "Ok".into() } else { String::new() };
        }
        for disk in &mut self.details.disks {
            if let Some(vhd) = &mut disk.vhd {
                vhd.attached = active;
            }
        }
    }

    fn require_off(&self, what: &str) -> Result<()> {
        if self.summary.state == VmState::Off {
            Ok(())
        } else {
            Err(Error::new(format!(
                "{what} requires the virtual machine to be turned off (it is currently {}).",
                self.summary.state.label().to_lowercase()
            )))
        }
    }

    fn sync_summary(&mut self) {
        self.summary.processor_count = self.details.processor.count;
        self.summary.memory_startup = self.details.memory.startup;
        self.summary.dynamic_memory = self.details.memory.dynamic;
        self.summary.notes = self.details.general.notes.clone();
        self.summary.has_checkpoints = !self.details.checkpoints.is_empty();
    }
}

impl DemoBackend {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State::new()),
            epoch: Instant::now(),
            pace: 1.0,
        }
    }

    /// A demo backend without artificial delays, for tests.
    #[cfg(test)]
    pub fn instant() -> Self {
        Self {
            pace: 0.0,
            ..Self::new()
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn pause(&self, millis: u64) {
        let scaled = (millis as f32 * self.pace) as u64;
        if scaled > 0 {
            std::thread::sleep(Duration::from_millis(scaled));
        }
    }

    /// Simulates a long operation in `steps` reported stages.
    fn work(&self, progress: ProgressFn<'_>, activity: &str, steps: &[&str], millis_per_step: u64) {
        for (i, step) in steps.iter().enumerate() {
            progress(Progress {
                percent: Some((i * 100 / steps.len()) as u8),
                message: format!("{activity} - {step}"),
            });
            self.pause(millis_per_step);
        }
    }

    /// Switches a VM through a transitional state into its final state.
    fn transition(&self, id: &str, via: VmState, to: VmState, millis: u64) -> Result<()> {
        self.state().vm(id)?.set_state(via);
        self.pause(millis);
        self.state().vm(id)?.set_state(to);
        Ok(())
    }
}

impl Default for DemoBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Backend for DemoBackend {
    fn host_info(&self) -> Result<HostInfo> {
        let state = self.state();
        let used: u64 = state.vms.iter().map(|v| v.summary.memory_assigned).sum();
        let mut host = state.host.clone();
        host.memory_available = host.memory_capacity.saturating_sub(used + 9 * GB);
        Ok(host)
    }

    fn list_vms(&self) -> Result<Vec<VmSummary>> {
        let t = self.epoch.elapsed().as_secs_f32();
        let mut state = self.state();
        let mut out = Vec::new();
        for (i, vm) in state.vms.iter_mut().enumerate() {
            vm.summary.uptime_secs = vm.started.map(|s| s.elapsed().as_secs()).unwrap_or(0);
            vm.summary.cpu_usage = if vm.summary.state == VmState::Running {
                // Smooth pseudo-random load around the VM's baseline.
                let phase = i as f32 * 1.7;
                let wave = (t * 0.35 + phase).sin() * 0.5 + (t * 1.3 + phase * 2.0).sin() * 0.3;
                (vm.load * (1.0 + wave)).clamp(0.0, 100.0) as u32
            } else {
                0
            };
            out.push(vm.summary.clone());
        }
        Ok(out)
    }

    fn vm_details(&self, id: &str) -> Result<VmDetails> {
        Ok(self.state().vm(id)?.details.clone())
    }

    fn switches(&self) -> Result<Vec<VSwitch>> {
        Ok(self.state().switches.clone())
    }

    fn net_adapters(&self) -> Result<Vec<HostNetAdapter>> {
        Ok(vec![
            HostNetAdapter {
                name: "Ethernet".into(),
                description: "Intel(R) Ethernet Controller I226-V".into(),
                status: "Up".into(),
            },
            HostNetAdapter {
                name: "Wi-Fi".into(),
                description: "MediaTek Wi-Fi 7 MT7925 Wireless LAN Card".into(),
                status: "Disconnected".into(),
            },
        ])
    }

    fn vhd_info(&self, path: &str) -> Result<VhdInfo> {
        let state = self.state();
        let mounted = state.mounted.iter().any(|m| m.eq_ignore_ascii_case(path));
        for vm in &state.vms {
            for disk in &vm.details.disks {
                if let Some(vhd) = &disk.vhd
                    && vhd.path.eq_ignore_ascii_case(path)
                {
                    return Ok(VhdInfo { attached: true, ..vhd.clone() });
                }
            }
        }
        if let Some(vhd) = state.vhds.iter().find(|v| v.path.eq_ignore_ascii_case(path)) {
            return Ok(VhdInfo { attached: mounted, ..vhd.clone() });
        }
        if !path.to_ascii_lowercase().ends_with(".vhdx") && !path.to_ascii_lowercase().ends_with(".vhd") {
            return Err(Error::new(format!("'{path}' is not a virtual hard disk.")));
        }
        Ok(VhdInfo {
            path: path.to_owned(),
            format: "VHDX".into(),
            kind: "Dynamic".into(),
            size: 127 * GB,
            file_size: 23 * GB,
            minimum_size: 40 * GB,
            parent_path: String::new(),
            attached: mounted,
            fragmentation: 12,
        })
    }

    fn thumbnail(&self, id: &str, width: u32, height: u32) -> Result<Option<Thumbnail>> {
        let (active, paused, seed) = {
            let mut state = self.state();
            let index = state.vms.iter().position(|v| v.summary.id == id).unwrap_or(0);
            let vm = state.vm(id)?;
            (
                vm.summary.state.is_active(),
                vm.summary.state == VmState::Paused,
                index as u32,
            )
        };
        if !active {
            return Ok(None);
        }
        // A stylized desktop: gradient wallpaper, a window and a taskbar.
        let t = if paused { 0.0 } else { self.epoch.elapsed().as_secs_f32() };
        let hue = seed as f32 * 0.9;
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let (fx, fy) = (x as f32 / width as f32, y as f32 / height as f32);
                let mut c = [
                    40.0 + 90.0 * (0.5 + 0.5 * (hue + fx * 2.0 + t * 0.05).sin()),
                    50.0 + 80.0 * (0.5 + 0.5 * (hue * 1.3 + fy * 2.5).cos()),
                    110.0 + 100.0 * (0.5 + 0.5 * (hue * 0.7 + fx + fy).sin()),
                ];
                let in_window = (0.18..0.72).contains(&fx) && (0.16..0.74).contains(&fy);
                if in_window {
                    c = if fy < 0.22 { [235.0, 238.0, 244.0] } else { [250.0, 250.0, 252.0] };
                    let line = ((fy - 0.28) * 14.0).fract() < 0.28 && fy > 0.28 && fx < 0.2 + 0.45 * (0.6 + 0.4 * ((fy * 40.0).sin()));
                    if line && fx > 0.22 {
                        c = [200.0, 205.0, 215.0];
                    }
                }
                if fy > 0.92 {
                    c = [24.0, 26.0, 32.0];
                    if ((fx - 0.5).abs() < 0.12) && (fx * 28.0).fract() < 0.55 && fy > 0.94 && fy < 0.985 {
                        c = [90.0, 150.0, 255.0];
                    }
                }
                rgba.extend_from_slice(&[c[0] as u8, c[1] as u8, c[2] as u8, 255]);
            }
        }
        Ok(Some(Thumbnail { width, height, rgba }))
    }

    fn host_gpus(&self) -> Result<Vec<HostGpu>> {
        Ok(demo_gpus())
    }

    fn guest_list(&self, id: &str, cred: &GuestCredential, path: &str) -> Result<GuestListing> {
        {
            let mut state = self.state();
            let vm = state.vm(id)?;
            if vm.summary.state != VmState::Running {
                return Err(Error::new("Could not open a PowerShell Direct session: the virtual machine is not running."));
            }
        }
        if cred.user.is_empty() {
            return Err(Error::new("Guest credentials are required."));
        }
        if cred.password == "wrong" {
            return Err(Error::new("Could not open a PowerShell Direct session: The credential is invalid."));
        }
        self.pause(250);
        let now = now_unix();
        let dir = |name: &str, age: i64| GuestEntry { name: name.into(), is_dir: true, size: 0, modified: now - age };
        let file = |name: &str, size: u64, age: i64| GuestEntry { name: name.into(), is_dir: false, size, modified: now - age };
        let normalized = path.trim_end_matches('\\').to_ascii_lowercase();
        let (path, entries) = match normalized.as_str() {
            "" => (String::new(), vec![dir("C:\\", 0), dir("D:\\", 0)]),
            "c:" => (
                "C:\\".to_owned(),
                vec![
                    dir("Program Files", 86_400 * 30),
                    dir("Users", 86_400 * 60),
                    dir("Windows", 86_400 * 2),
                    file("pagefile.sys", 2 * GB, 3600),
                ],
            ),
            "c:\\users" => ("C:\\Users".to_owned(), vec![dir("Public", 86_400 * 60), dir(&cred.user, 86_400)]),
            "d:" => ("D:\\".to_owned(), vec![dir("Projects", 86_400 * 4), file("backup.zip", 734 * MB, 86_400 * 9)]),
            other if other.starts_with("c:\\users\\") => (
                path.trim_end_matches('\\').to_owned(),
                vec![
                    dir("Desktop", 3600 * 5),
                    dir("Documents", 86_400 * 3),
                    dir("Downloads", 3600 * 2),
                    file("notes.txt", 1_834, 3600 * 26),
                    file("report-final.docx", 284_112, 86_400 * 5),
                    file("setup.exe", 48 * MB, 86_400 * 12),
                ],
            ),
            _ => (path.trim_end_matches('\\').to_owned(), vec![file("readme.txt", 512, 86_400 * 7)]),
        };
        Ok(GuestListing { path, entries })
    }

    fn execute(&self, action: &Action, progress: ProgressFn<'_>) -> Result<Value> {
        use Action::*;
        match action {
            Start { id, .. } => {
                if !self.state().vm(id)?.summary.state.can_start() {
                    return Err(Error::new("The virtual machine is already running."));
                }
                self.transition(id, VmState::Starting, VmState::Running, 900)?;
            }
            TurnOff { id, .. } => self.transition(id, VmState::Stopping, VmState::Off, 400)?,
            ShutDown { id, .. } => self.transition(id, VmState::Stopping, VmState::Off, 1800)?,
            Save { id, .. } => self.transition(id, VmState::Saving, VmState::Saved, 1200)?,
            Pause { id, .. } => self.transition(id, VmState::Pausing, VmState::Paused, 250)?,
            Resume { id, .. } => self.transition(id, VmState::Resuming, VmState::Running, 250)?,
            Reset { id, .. } => self.transition(id, VmState::Resetting, VmState::Running, 900)?,
            DeleteSavedState { id, .. } => self.state().vm(id)?.set_state(VmState::Off),
            Connect { id, .. } => {
                self.state().vm(id)?;
                return Err(Error::new("The demo has no console to connect to. On a real host this opens Virtual Machine Connection."));
            }

            CreateVm(spec) => {
                self.state().check_switch_scope(&spec.switch_name, &spec.name)?;
                self.work(progress, "Creating virtual machine", &["Creating configuration", "Configuring storage", "Configuring firmware", "Finishing"], 350);
                let id = self.state().create_vm(spec);
                return Ok(json!({ "id": id }));
            }
            RenameVm { id, new_name, .. } => {
                if new_name.trim().is_empty() {
                    return Err(Error::new("A name is required."));
                }
                let mut state = self.state();
                state.vm(id)?.summary.name = new_name.clone();
                let cut = state.enforce_switch_scope(id);
                return Ok(json!({ "disconnected": cut }));
            }
            RenameMany { renames, folder_move, .. } => {
                if let Some((from, to)) = folder_move
                    && !from.is_empty()
                {
                    // A folder takes its switches along.
                    for switch in &mut self.state().switches {
                        let scope = switch.folder();
                        if !scope.is_empty() && crate::folders::is_within(&scope, from) {
                            let rest = scope[from.len()..].trim_start_matches('/');
                            let moved = crate::folders::normalize(&format!("{to}/{rest}"));
                            switch.notes = notes_with_folder(&switch.notes, &moved);
                        }
                    }
                }
                let mut cut = Vec::new();
                for (i, (id, new_name)) in renames.iter().enumerate() {
                    progress(Progress { percent: Some((i * 100 / renames.len().max(1)) as u8), message: format!("Moving virtual machines - {new_name}") });
                    self.pause(120);
                    let mut state = self.state();
                    state.vm(id)?.summary.name = new_name.clone();
                    for name in state.enforce_switch_scope(id) {
                        if !cut.contains(&name) {
                            cut.push(name);
                        }
                    }
                }
                return Ok(json!({ "disconnected": cut }));
            }
            FetchImage { source, language, folder, cancel } => {
                let Some(source) = crate::fetch::source(source) else {
                    return Err(Error::new(format!("There is no image called {source}.")));
                };
                let owner = source.publisher();
                let microsoft = source.microsoft().is_some();
                let file_name = match source.id {
                    "ubuntu-desktop" => "ubuntu-26.04.1-desktop-amd64.iso".to_owned(),
                    "ubuntu-server" => "ubuntu-26.04.1-live-server-amd64.iso".to_owned(),
                    "debian" => "debian-13.8.0-amd64-netinst.iso".to_owned(),
                    "kali" => "kali-linux-2026.3-installer-amd64.iso".to_owned(),
                    "mint" => "linuxmint-22.3-cinnamon-64bit.iso".to_owned(),
                    "fedora" => "Fedora-Workstation-Live-45-1.4.x86_64.iso".to_owned(),
                    "arch" => "archlinux-2026.12.01-x86_64.iso".to_owned(),
                    "windows-11" | "windows-10" => format!("CLIENTENTERPRISEEVAL_OEMRET_x64FRE_{language}.iso"),
                    _ => format!("SERVER_EVAL_x64FRE_{language}.iso"),
                };
                if microsoft {
                    progress(Progress { percent: None, message: t!("Asking Microsoft for {title}", title = source.title) });
                    self.pause(500);
                } else {
                    progress(Progress { percent: None, message: t!("Getting the signed checksum list from {owner}", owner = owner) });
                    self.pause(500);
                    progress(Progress { percent: None, message: t!("Checking the signature of {owner}", owner = owner) });
                    self.pause(400);
                }
                let total = source.approx_size;
                for step in 0..=20u64 {
                    if cancel.is_cancelled() {
                        return Err(Error::new(crate::fetch::CANCELLED));
                    }
                    let done = total * step / 20;
                    progress(Progress {
                        percent: Some((step * 5) as u8),
                        message: t!("Downloading {file}: {done} of {total}", file = file_name, done = crate::util::fmt_bytes(done), total = crate::util::fmt_bytes(total)),
                    });
                    self.pause(150);
                }
                let last = if microsoft {
                    t!("Checking that {file} is a Windows installation image", file = file_name)
                } else {
                    t!("Comparing {file} with its signed checksum", file = file_name)
                };
                progress(Progress { percent: Some(100), message: last });
                self.pause(300);
                let key = source.keys().first().map_or("", |key| key.fingerprint);
                return Ok(json!({
                    "path": format!(r"{folder}\{file_name}"),
                    "file_name": file_name,
                    "size": total,
                    "sha256": "0".repeat(64),
                    "vouched": if microsoft { "microsoft" } else { "signature" },
                    "signer": if microsoft { String::new() } else { format!("{owner} (simulated)") },
                    "fingerprint": key,
                    "host": if microsoft { "software-static.download.prss.microsoft.com" } else { "" },
                    "reused": false,
                }));
            }
            CheckImage { path, cancel } => {
                let file_name = crate::util::file_name(path).to_owned();
                progress(Progress { percent: None, message: t!("Getting the checksums Microsoft publishes").to_owned() });
                self.pause(400);
                for step in 0..=10u8 {
                    if cancel.is_cancelled() {
                        return Err(Error::new(crate::fetch::CANCELLED));
                    }
                    progress(Progress { percent: Some(step * 10), message: t!("Computing the checksum of {file}", file = file_name) });
                    self.pause(120);
                }
                // The demonstration knows one genuine image by its name.
                let matched = file_name.to_ascii_lowercase().starts_with("win11");
                return Ok(json!({
                    "file_name": file_name,
                    "size": 6_000_000_000u64,
                    "sha256": "0".repeat(64),
                    "matched": matched,
                    "product": if matched { "Windows 11" } else { "" },
                    "edition": if matched { "English 64-bit" } else { "" },
                    "published": 114,
                }));
            }
            RemoveSetupDisc { id, .. } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                let before = vm.details.dvds.len();
                vm.details.dvds.retain(|d| !crate::media::is_setup_disc(&d.path));
                if vm.details.dvds.len() == before {
                    return Err(Error::new("This virtual machine has no setup disc."));
                }
            }
            CaptureTemplate { id, path, .. } => {
                let size = {
                    let mut state = self.state();
                    let vm = state.vm(id)?;
                    if vm.summary.state != VmState::Off {
                        return Err(Error::new("Saving a full template requires the virtual machine to be turned off (it is currently running)."));
                    }
                    vm.details.disks.iter().filter_map(|d| d.vhd.as_ref()).map(|v| v.file_size).sum::<u64>()
                };
                self.work(progress, "Saving template", &["Copying the virtual machine (20%)", "Copying the virtual machine (55%)", "Copying the virtual machine (90%)"], 600);
                return Ok(json!({ "path": path, "size": size }));
            }
            DeleteTemplate { .. } => self.pause(300),
            CreateFromTemplate { spec, .. } => {
                self.state().check_switch_scope(&spec.switch_name, &spec.name)?;
                self.work(progress, "Creating from template", &["Checking compatibility", "Copying the disks (30%)", "Copying the disks (75%)", "Applying settings"], 500);
                let mut state = self.state();
                let id = state.create_vm(spec);
                // A copy of an installed machine starts with its system.
                let vm = state.vm(&id)?;
                vm.has_os = true;
                vm.details.dvds.clear();
                return Ok(json!({ "id": id }));
            }
            DeleteVm { id, .. } => {
                {
                    let mut state = self.state();
                    let vm = state.vm(id)?;
                    if !matches!(vm.summary.state, VmState::Off | VmState::Saved) {
                        return Err(Error::new("Turn the virtual machine off before deleting it."));
                    }
                }
                self.work(progress, "Deleting virtual machine", &["Removing configuration", "Deleting virtual hard disks"], 300);
                self.state().vms.retain(|v| v.summary.id != *id);
                return Ok(json!({ "not_deleted": [] }));
            }
            ExportVm { id, path, .. } => {
                let leaf = crate::folders::leaf(&self.state().vm(id)?.summary.name);
                self.work(progress, "Exporting", &["Configuration", "Virtual hard disks (12%)", "Virtual hard disks (47%)", "Virtual hard disks (83%)", "Finishing"], 700);
                return Ok(json!({ "path": format!(r"{path}\{leaf}") }));
            }
            ImportVm { path, .. } => {
                self.work(progress, "Importing virtual machine", &["Checking compatibility", "Importing"], 600);
                let name = crate::util::file_name(path).trim_end_matches(".vmcx").to_owned();
                let spec = NewVmSpec {
                    name: if name.is_empty() { "Imported VM".into() } else { name },
                    generation: 2,
                    processor_count: 2,
                    memory_startup: 4 * GB,
                    dynamic_memory: true,
                    switch_name: "Default Switch".into(),
                    base_path: String::new(),
                    disk: NewDisk::Create { size: 127 * GB },
                    iso_path: String::new(),
                    secure_boot: true,
                    secure_boot_template: "MicrosoftWindows".into(),
                    tpm: false,
                    nested_virtualization: false,
                    automatic_checkpoints: false,
                    start_after_creation: false,
                    unattend: None,
                };
                let id = self.state().create_vm(&spec);
                return Ok(json!({ "id": id, "name": spec.name, "notes": [] }));
            }

            Checkpoint { id, checkpoint_name, .. } => {
                {
                    let mut state = self.state();
                    let vm = state.vm(id)?;
                    if !vm.details.gpu.adapters.is_empty() && vm.summary.state.is_active() {
                        return Err(Error::new("Checkpoints cannot be taken while a GPU partition is in use."));
                    }
                }
                self.pause(700);
                let mut state = self.state();
                state.next_id += 1;
                let checkpoint_id = guid(state.next_id);
                let vm = state.vm(id)?;
                let name = if checkpoint_name.trim().is_empty() {
                    format!("{} - ({})", crate::folders::leaf(&vm.summary.name), crate::util::fmt_time(now_unix()))
                } else {
                    checkpoint_name.trim().to_owned()
                };
                let kind = if vm.details.general.checkpoint_type == "Standard" { "Standard" } else { "Production" };
                vm.details.checkpoints.push(crate::model::Checkpoint {
                    id: checkpoint_id.clone(),
                    name,
                    parent_id: vm.details.current_checkpoint_id.clone(),
                    created: now_unix(),
                    kind: kind.into(),
                });
                vm.details.current_checkpoint_id = checkpoint_id;
                vm.sync_summary();
            }
            ApplyCheckpoint { id, checkpoint_id, .. } => {
                self.pause(900);
                let mut state = self.state();
                let vm = state.vm(id)?;
                if !vm.details.checkpoints.iter().any(|c| c.id == *checkpoint_id) {
                    return Err(Error::new("The checkpoint no longer exists."));
                }
                vm.details.current_checkpoint_id = checkpoint_id.clone();
                vm.set_state(VmState::Off);
            }
            RenameCheckpoint { id, checkpoint_id, new_name } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                let checkpoint = vm.details.checkpoints.iter_mut().find(|c| c.id == *checkpoint_id).ok_or_else(|| Error::new("The checkpoint no longer exists."))?;
                checkpoint.name = new_name.clone();
            }
            DeleteCheckpoint { id, checkpoint_id, include_children, .. } => {
                self.pause(600);
                let mut state = self.state();
                let vm = state.vm(id)?;
                let Some(target) = vm.details.checkpoints.iter().find(|c| c.id == *checkpoint_id).cloned() else {
                    return Err(Error::new("The checkpoint no longer exists."));
                };
                let mut doomed = vec![target.id.clone()];
                if *include_children {
                    loop {
                        let more: Vec<String> = vm.details.checkpoints.iter().filter(|c| doomed.contains(&c.parent_id) && !doomed.contains(&c.id)).map(|c| c.id.clone()).collect();
                        if more.is_empty() {
                            break;
                        }
                        doomed.extend(more);
                    }
                }
                // Children of a removed checkpoint are re-parented to its parent.
                for checkpoint in &mut vm.details.checkpoints {
                    if !doomed.contains(&checkpoint.id) && doomed.contains(&checkpoint.parent_id) {
                        checkpoint.parent_id = target.parent_id.clone();
                    }
                }
                if doomed.contains(&vm.details.current_checkpoint_id) {
                    vm.details.current_checkpoint_id = target.parent_id.clone();
                }
                vm.details.checkpoints.retain(|c| !doomed.contains(&c.id));
                vm.sync_summary();
            }
            ExportCheckpoint { id, path, .. } => {
                let leaf = crate::folders::leaf(&self.state().vm(id)?.summary.name);
                self.work(progress, "Exporting", &["Configuration", "Virtual hard disks (35%)", "Virtual hard disks (80%)"], 600);
                return Ok(json!({ "path": format!(r"{path}\{leaf}") }));
            }

            SetProcessor { id, settings } => {
                let mut state = self.state();
                let cpus = state.host.logical_processors;
                let vm = state.vm(id)?;
                if settings.count != vm.details.processor.count {
                    vm.require_off("Changing the number of processors")?;
                }
                if settings.count == 0 || settings.count > cpus {
                    return Err(Error::new(format!("The number of virtual processors must be between 1 and {cpus}.")));
                }
                if settings.nested_virtualization != vm.details.processor.nested_virtualization {
                    vm.require_off("Changing nested virtualization")?;
                }
                vm.details.processor = settings.clone();
                vm.sync_summary();
            }
            SetMemory { id, settings } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                if settings.dynamic != vm.details.memory.dynamic {
                    vm.require_off("Changing dynamic memory")?;
                }
                if settings.dynamic && !(settings.minimum <= settings.startup && settings.startup <= settings.maximum) {
                    return Err(Error::new("Startup memory must be between the minimum and maximum memory."));
                }
                vm.details.memory = settings.clone();
                if vm.summary.state.is_active() {
                    vm.summary.memory_assigned = settings.startup;
                }
                vm.sync_summary();
            }
            SetGeneral { id, settings } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                vm.details.general = settings.clone();
                vm.sync_summary();
            }
            SetSecureBoot { id, enabled, template } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                vm.require_off("Changing Secure Boot")?;
                vm.details.firmware.secure_boot = *enabled;
                if *enabled {
                    vm.details.firmware.secure_boot_template = template.clone();
                }
            }
            SetBootOrder { id, order } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                let current = vm.details.firmware.boot_order.clone();
                if order.len() != current.len() || order.iter().any(|&i| i >= current.len()) {
                    return Err(Error::new("The boot order changed in the meantime. Try again."));
                }
                vm.details.firmware.boot_order = order.iter().map(|&i| current[i].clone()).collect();
            }
            SetTpm { id, enabled } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                vm.require_off("Changing the virtual TPM")?;
                vm.details.security.tpm_enabled = *enabled;
            }
            SetIntegrationService { id, service_id, enabled, .. } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                let service = vm.details.integration_services.iter_mut().find(|s| s.id == *service_id).ok_or_else(|| Error::new("The integration service was not found."))?;
                service.enabled = *enabled;
                service.status = if *enabled { "OK".into() } else { String::new() };
            }

            AddDisk { id, path } => {
                let info = self.vhd_info(path)?;
                let mut state = self.state();
                let vm = state.vm(id)?;
                let location = next_location(&vm.details);
                vm.details.disks.push(DiskDrive {
                    slot: DriveSlot { controller_type: "SCSI".into(), controller_number: 0, controller_location: location },
                    path: path.clone(),
                    disk_number: None,
                    vhd: Some(info),
                });
            }
            RemoveDisk { id, slot } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                vm.details.disks.retain(|d| d.slot != *slot);
            }
            AddDvd { id, path } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                let location = next_location(&vm.details);
                vm.details.dvds.push(DvdDrive {
                    slot: DriveSlot { controller_type: "SCSI".into(), controller_number: 0, controller_location: location },
                    path: path.clone(),
                });
            }
            SetDvdMedia { id, slot, path } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                let dvd = vm.details.dvds.iter_mut().find(|d| d.slot == *slot).ok_or_else(|| Error::new("The DVD drive no longer exists."))?;
                dvd.path = path.clone();
            }
            RemoveDvd { id, slot } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                vm.details.dvds.retain(|d| d.slot != *slot);
            }
            AddScsiController { id } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                vm.require_off("Adding a SCSI controller")?;
                if vm.details.scsi_controllers >= 4 {
                    return Err(Error::new("A virtual machine can have at most 4 SCSI controllers."));
                }
                vm.details.scsi_controllers += 1;
            }

            AddNic { id, switch_name } => {
                let mut state = self.state();
                let vm_name = state.vm(id)?.summary.name.clone();
                state.check_switch_scope(switch_name, &vm_name)?;
                state.next_id += 1;
                let n = state.next_id;
                let vm = state.vm(id)?;
                vm.details.nics.push(Nic {
                    id: format!("Microsoft:{id}\\{}", guid(5000 + n)),
                    name: "Network Adapter".into(),
                    switch_name: switch_name.clone(),
                    mac_address: format!("00155D03{:02X}{:02X}", n % 256, (n * 13) % 256),
                    dynamic_mac: true,
                    ..Default::default()
                });
            }
            RemoveNic { id, nic_id, .. } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                vm.details.nics.retain(|n| n.id != *nic_id);
            }
            SetNic { id, nic_id, config, .. } => {
                let mut state = self.state();
                let vm_name = state.vm(id)?.summary.name.clone();
                state.check_switch_scope(&config.switch_name, &vm_name)?;
                let vm = state.vm(id)?;
                let nic = vm.details.nics.iter_mut().find(|n| n.id == *nic_id).ok_or_else(|| Error::new("The network adapter no longer exists."))?;
                if !config.dynamic_mac {
                    let hex: String = config.mac_address.chars().filter(char::is_ascii_hexdigit).collect();
                    if hex.len() != 12 {
                        return Err(Error::new("A static MAC address needs 12 hexadecimal digits."));
                    }
                    nic.mac_address = hex.to_ascii_uppercase();
                }
                nic.switch_name = config.switch_name.clone();
                nic.vlan_id = config.vlan_id;
                nic.dynamic_mac = config.dynamic_mac;
                nic.mac_spoofing = config.mac_spoofing;
            }

            CreateSwitch { name, kind, net_adapter, allow_management_os, folder } => {
                self.pause(800);
                let mut state = self.state();
                if state.switches.iter().any(|s| s.name.eq_ignore_ascii_case(name)) {
                    return Err(Error::new(format!("A virtual switch named '{name}' already exists.")));
                }
                state.next_id += 1;
                let id = guid(9000 + state.next_id);
                let description = match net_adapter.as_str() {
                    "Ethernet" => "Intel(R) Ethernet Controller I226-V",
                    "Wi-Fi" => "MediaTek Wi-Fi 7 MT7925 Wireless LAN Card",
                    other => other,
                };
                state.switches.push(VSwitch {
                    id,
                    name: name.clone(),
                    kind: *kind,
                    net_adapter: if *kind == SwitchKind::External { description.to_owned() } else { String::new() },
                    allow_management_os: *kind != SwitchKind::Private && (*kind == SwitchKind::Internal || *allow_management_os),
                    notes: notes_with_folder("", folder),
                    managed_by: String::new(),
                });
            }
            SetSwitchNotes { id, notes, .. } => {
                let mut state = self.state();
                if let Some(switch) = state.switches.iter().find(|s| s.id == *id)
                    && let Some(owner) = switch.owner()
                {
                    return Err(Error::new(format!("The switch \"{}\" belongs to {owner} and is left as it is.", switch.name)));
                }
                let switch = state.switches.iter_mut().find(|s| s.id == *id).ok_or_else(|| Error::new("The virtual switch no longer exists."))?;
                switch.notes = notes.clone();
                // Virtual machines outside the switch's folder lose it.
                let switch = switch.clone();
                let mut cut = Vec::new();
                for vm in &mut state.vms {
                    let folder = crate::folders::folder_of(&vm.summary.name);
                    for nic in &mut vm.details.nics {
                        if nic.switch_name == switch.name && !switch.usable_in(&folder) {
                            nic.switch_name.clear();
                            if !cut.contains(&vm.summary.name) {
                                cut.push(vm.summary.name.clone());
                            }
                        }
                    }
                }
                return Ok(json!({ "disconnected_vms": cut }));
            }
            ResetSwitches { remove, ensure, reconnect_to } => {
                self.work(progress, "Resetting virtual switches", &["Removing switches", "Creating the standard switches"], 500);
                let mut state = self.state();
                let target = if state.switches.iter().any(|s| s.name == *reconnect_to) { reconnect_to.clone() } else { String::new() };
                // Windows' own switch and those of other programs stay,
                // whatever was asked.
                let removed: Vec<String> = state
                    .switches
                    .iter()
                    .filter(|s| !s.is_protected() && remove.iter().any(|(id, _)| id == &s.id))
                    .map(|s| s.name.clone())
                    .collect();
                state.switches.retain(|s| s.is_protected() || !remove.iter().any(|(id, _)| id == &s.id));
                for vm in &mut state.vms {
                    for nic in &mut vm.details.nics {
                        if removed.contains(&nic.switch_name) {
                            nic.switch_name = target.clone();
                        }
                    }
                }
                for (name, kind) in ensure {
                    if !state.switches.iter().any(|s| s.name == *name && s.kind == *kind) {
                        state.next_id += 1;
                        let id = guid(9000 + state.next_id);
                        state.switches.push(VSwitch {
                            id,
                            name: name.clone(),
                            kind: *kind,
                            net_adapter: String::new(),
                            allow_management_os: *kind == SwitchKind::Internal,
                            notes: String::new(),
                            managed_by: String::new(),
                        });
                    }
                }
            }
            RemoveSwitch { id, .. } => {
                let mut state = self.state();
                if let Some(switch) = state.switches.iter().find(|s| s.id == *id)
                    && let Some(owner) = switch.owner()
                {
                    return Err(Error::new(format!("The switch \"{}\" belongs to {owner} and is left as it is.", switch.name)));
                }
                let Some(name) = state.switches.iter().find(|s| s.id == *id).map(|s| s.name.clone()) else {
                    return Err(Error::new("The virtual switch no longer exists."));
                };
                state.switches.retain(|s| s.id != *id);
                for vm in &mut state.vms {
                    for nic in &mut vm.details.nics {
                        if nic.switch_name == name {
                            nic.switch_name.clear();
                        }
                    }
                }
            }
            RenameSwitch { id, new_name, .. } => {
                let mut state = self.state();
                if let Some(switch) = state.switches.iter().find(|s| s.id == *id)
                    && let Some(owner) = switch.owner()
                {
                    return Err(Error::new(format!("The switch \"{}\" belongs to {owner} and is left as it is.", switch.name)));
                }
                let Some(old) = state.switches.iter().find(|s| s.id == *id).map(|s| s.name.clone()) else {
                    return Err(Error::new("The virtual switch no longer exists."));
                };
                for switch in &mut state.switches {
                    if switch.id == *id {
                        switch.name = new_name.clone();
                    }
                }
                for vm in &mut state.vms {
                    for nic in &mut vm.details.nics {
                        if nic.switch_name == old {
                            nic.switch_name = new_name.clone();
                        }
                    }
                }
            }

            CreateVhd { path, size, kind, parent_path } => {
                self.pause(500);
                let mut state = self.state();
                let taken = state.vhds.iter().any(|v| v.path.eq_ignore_ascii_case(path))
                    || state.vms.iter().any(|vm| vm.details.disks.iter().any(|d| d.path.eq_ignore_ascii_case(path)));
                if taken {
                    return Err(Error::new(format!("The file '{path}' already exists.")));
                }
                if *kind == VhdKind::Differencing && parent_path.is_empty() {
                    return Err(Error::new("A differencing disk needs a parent disk."));
                }
                state.vhds.push(VhdInfo {
                    path: path.clone(),
                    format: if path.to_ascii_lowercase().ends_with(".vhd") { "VHD".into() } else { "VHDX".into() },
                    kind: match kind {
                        VhdKind::Dynamic => "Dynamic".into(),
                        VhdKind::Fixed => "Fixed".into(),
                        VhdKind::Differencing => "Differencing".into(),
                    },
                    size: *size,
                    file_size: if *kind == VhdKind::Fixed { *size } else { 4 * MB },
                    minimum_size: 0,
                    parent_path: parent_path.clone(),
                    attached: false,
                    fragmentation: 0,
                });
            }
            ResizeVhd { path, size } => {
                self.pause(500);
                let mut state = self.state();
                for vhd in state.vhds.iter_mut().filter(|v| v.path.eq_ignore_ascii_case(path)) {
                    if *size < vhd.minimum_size {
                        return Err(Error::new("The disk cannot be shrunk below its minimum size."));
                    }
                    vhd.size = *size;
                }
                for vm in &mut state.vms {
                    for disk in &mut vm.details.disks {
                        if let Some(vhd) = &mut disk.vhd
                            && vhd.path.eq_ignore_ascii_case(path)
                        {
                            if *size < vhd.minimum_size {
                                return Err(Error::new("The disk cannot be shrunk below its minimum size."));
                            }
                            vhd.size = *size;
                        }
                    }
                }
            }
            ConvertVhd { path, destination, kind } => {
                let source = self.vhd_info(path)?;
                if self.state().vhds.iter().any(|v| v.path.eq_ignore_ascii_case(destination)) {
                    return Err(Error::new(format!("The file '{destination}' already exists.")));
                }
                self.work(progress, "Converting", &["10%", "35%", "60%", "85%"], 600);
                let fixed = *kind == VhdKind::Fixed;
                self.state().vhds.push(VhdInfo {
                    path: destination.clone(),
                    format: if destination.to_ascii_lowercase().ends_with(".vhd") { "VHD".into() } else { "VHDX".into() },
                    kind: if fixed { "Fixed".into() } else { "Dynamic".into() },
                    file_size: if fixed { source.size } else { source.file_size },
                    parent_path: String::new(),
                    attached: false,
                    fragmentation: 0,
                    ..source
                });
            }
            CompactVhd { path } => {
                self.work(progress, "Compacting", &["Scanning", "Reclaiming space"], 700);
                let mut state = self.state();
                for vm in &mut state.vms {
                    for disk in &mut vm.details.disks {
                        if let Some(vhd) = &mut disk.vhd
                            && vhd.path.eq_ignore_ascii_case(path)
                        {
                            vhd.file_size = vhd.file_size * 8 / 10;
                            vhd.fragmentation = 0;
                        }
                    }
                }
            }
            MergeVhd { path } => {
                if self.vhd_info(path)?.kind != "Differencing" {
                    return Err(Error::new("Only differencing disks can be merged into their parent."));
                }
                self.work(progress, "Merging", &["25%", "75%"], 600);
                // The merged disk goes away; its parent keeps the data.
                self.state().vhds.retain(|v| !v.path.eq_ignore_ascii_case(path));
            }
            MountVhd { path, .. } => {
                self.pause(500);
                let mut state = self.state();
                if state.vms.iter().any(|vm| vm.summary.state.is_active() && vm.details.disks.iter().any(|d| d.path.eq_ignore_ascii_case(path))) {
                    return Err(Error::new("The disk is in use by a running virtual machine."));
                }
                if !state.mounted.iter().any(|m| m.eq_ignore_ascii_case(path)) {
                    state.mounted.push(path.clone());
                }
                let letter = (b'E' + (state.mounted.len() as u8 - 1) % 20) as char;
                return Ok(json!({ "volumes": [{ "root": format!("{letter}:\\"), "label": "Windows", "file_system": "NTFS", "size": 126 * GB }] }));
            }
            DismountVhd { path } => {
                self.state().mounted.retain(|m| !m.eq_ignore_ascii_case(path));
            }

            SetHostSettings { default_vm_path, default_vhd_path, enhanced_session_mode } => {
                let mut state = self.state();
                state.host.default_vm_path = default_vm_path.clone();
                state.host.default_vhd_path = default_vhd_path.clone();
                state.host.enhanced_session_mode = *enhanced_session_mode;
            }
            RestartElevated => return Err(Error::new("The demo does not need elevation.")),
            OpenPath { .. } => return Err(Error::new("The demo has no real files to open.")),

            SendToGuest { id, sources, .. } => {
                {
                    let mut state = self.state();
                    let vm = state.vm(id)?;
                    if vm.summary.state != VmState::Running {
                        return Err(Error::new("The virtual machine must be running to receive files."));
                    }
                    if let Some(service) = vm.details.integration_services.iter_mut().find(|s| s.name == "Guest Service Interface") {
                        service.enabled = true;
                        service.status = "OK".into();
                    }
                }
                for (i, source) in sources.iter().enumerate() {
                    progress(Progress { percent: Some((i * 100 / sources.len().max(1)) as u8), message: format!("Sending files - {}", crate::util::file_name(source)) });
                    self.pause(450);
                }
                return Ok(json!({ "copied": sources.len() }));
            }
            GuestUpload { sources, .. } | GuestDownload { sources, .. } => {
                for (i, source) in sources.iter().enumerate() {
                    progress(Progress { percent: Some((i * 100 / sources.len().max(1)) as u8), message: format!("Copying - {}", crate::util::file_name(source)) });
                    self.pause(450);
                }
                return Ok(json!({ "copied": sources.len() }));
            }
            GuestDelete { .. } | GuestMkdir { .. } => self.pause(200),

            EnableGpu { id, setup, .. } => {
                self.state().vm(id)?.require_off("Enabling GPU acceleration")?;
                let gpu = demo_gpus().into_iter().find(|g| setup.instance_path.is_empty() || g.instance_path == setup.instance_path).ok_or_else(|| Error::new("The selected GPU cannot be partitioned. Update its driver, or pick another GPU."))?;
                // As on a real host, drivers go in first and a failure there
                // leaves the virtual machine untouched.
                if setup.install_drivers && !self.state().vm(id)?.has_os {
                    return Err(Error::new(NO_WINDOWS));
                }
                let mut steps = vec!["Checking the host GPU"];
                if setup.install_drivers {
                    steps.extend(["Collecting host driver files", "Mounting the system disk", "Copying nv_dispi.inf_amd64_5c8b1d3e9a7f2b60", "Copying system files"]);
                }
                steps.extend(["Attaching the GPU partition", "Configuring the virtual machine"]);
                self.work(progress, "GPU acceleration", &steps, 550);
                let mut state = self.state();
                let vm = state.vm(id)?;
                let mut changes = Vec::new();
                vm.details.gpu = GpuState {
                    adapters: vec![GpuAdapter { instance_path: gpu.instance_path.clone(), max_vram: 1_000_000_000 * setup.resource_percent as u64 / 100 }],
                    guest_controlled_cache_types: true,
                    low_mmio: GB,
                    high_mmio: 32 * GB,
                };
                if vm.details.general.automatic_checkpoints {
                    vm.details.general.automatic_checkpoints = false;
                    changes.push("Automatic checkpoints were turned off.");
                }
                if vm.details.general.automatic_stop_action == "Save" {
                    vm.details.general.automatic_stop_action = "ShutDown".into();
                    changes.push("The automatic stop action was changed from Save to Shut down.");
                }
                let driver = if setup.install_drivers { format!("{} {}", gpu.name, gpu.driver_version) } else { String::new() };
                return Ok(json!({ "changes": changes, "driver": driver }));
            }
            UpdateGpuDrivers { id, .. } => {
                self.state().vm(id)?.require_off("Installing GPU drivers")?;
                if !self.state().vm(id)?.has_os {
                    return Err(Error::new(NO_WINDOWS));
                }
                self.work(progress, "GPU drivers", &["Collecting host driver files", "Mounting the system disk", "Copying nv_dispi.inf_amd64_5c8b1d3e9a7f2b60", "Copying system files", "Finishing"], 550);
                let gpu = &demo_gpus()[0];
                return Ok(json!({ "driver": format!("{} {}", gpu.name, gpu.driver_version) }));
            }
            DisableGpu { id, .. } => {
                let mut state = self.state();
                let vm = state.vm(id)?;
                vm.require_off("Disabling GPU acceleration")?;
                vm.details.gpu.adapters.clear();
            }
        }
        Ok(Value::Null)
    }

    fn open_console(&self, _id: &str, wake: Waker, _request: Request) -> Console {
        crate::console::demo::open(wake)
    }

    fn label(&self) -> &'static str {
        "Demo"
    }
}

fn next_location(details: &VmDetails) -> u32 {
    let used: Vec<u32> = details
        .disks
        .iter()
        .map(|d| &d.slot)
        .chain(details.dvds.iter().map(|d| &d.slot))
        .filter(|s| s.controller_type == "SCSI" && s.controller_number == 0)
        .map(|s| s.controller_location)
        .collect();
    (0..64).find(|l| !used.contains(l)).unwrap_or(63)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(backend: &DemoBackend, action: Action) -> Result<Value> {
        backend.execute(&action, &mut |_| {})
    }

    fn find(backend: &DemoBackend, name: &str) -> VmSummary {
        backend
            .list_vms()
            .unwrap()
            .into_iter()
            .find(|v| v.name == name)
            .unwrap_or_else(|| panic!("no VM named {name}"))
    }

    #[test]
    fn power_cycle() {
        let b = DemoBackend::instant();
        let vm = find(&b, "TestOne/TestTwo");
        assert_eq!(vm.state, VmState::Off);
        run(&b, Action::Start { id: vm.id.clone(), name: vm.name.clone() }).unwrap();
        assert_eq!(find(&b, "TestOne/TestTwo").state, VmState::Running);
        assert!(run(&b, Action::Start { id: vm.id.clone(), name: vm.name.clone() }).is_err());
        run(&b, Action::Pause { id: vm.id.clone(), name: vm.name.clone() }).unwrap();
        assert_eq!(find(&b, "TestOne/TestTwo").state, VmState::Paused);
        run(&b, Action::TurnOff { id: vm.id.clone(), name: vm.name.clone() }).unwrap();
        let off = find(&b, "TestOne/TestTwo");
        assert_eq!(off.state, VmState::Off);
        assert_eq!(off.memory_assigned, 0);
    }

    #[test]
    fn create_rename_delete() {
        let b = DemoBackend::instant();
        let before = b.list_vms().unwrap().len();
        let spec = NewVmSpec {
            name: "New/Folder/Box".into(),
            generation: 2,
            processor_count: 2,
            memory_startup: 2 * GB,
            dynamic_memory: false,
            switch_name: String::new(),
            base_path: String::new(),
            disk: NewDisk::Create { size: 40 * GB },
            iso_path: r"C:\iso\x.iso".into(),
            secure_boot: true,
            secure_boot_template: "MicrosoftWindows".into(),
            tpm: true,
            nested_virtualization: false,
            automatic_checkpoints: false,
            start_after_creation: false,
            unattend: None,
        };
        let id = run(&b, Action::CreateVm(spec)).unwrap()["id"].as_str().unwrap().to_owned();
        assert_eq!(b.list_vms().unwrap().len(), before + 1);
        let details = b.vm_details(&id).unwrap();
        assert_eq!(details.disks.len(), 1);
        assert_eq!(details.dvds[0].path, r"C:\iso\x.iso");
        assert!(details.firmware.boot_order[0].description.starts_with("DVD drive"));
        assert!(details.security.tpm_enabled);

        run(&b, Action::RenameVm { id: id.clone(), name: "New/Folder/Box".into(), new_name: "Elsewhere/Box".into() }).unwrap();
        assert_eq!(find(&b, "Elsewhere/Box").id, id);
        run(&b, Action::DeleteVm { id, name: "Elsewhere/Box".into(), delete_disks: true }).unwrap();
        assert_eq!(b.list_vms().unwrap().len(), before);
    }

    fn switch(backend: &DemoBackend, name: &str) -> VSwitch {
        backend.switches().unwrap().into_iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no switch named {name}"))
    }

    fn nic_switches(backend: &DemoBackend, vm: &str) -> Vec<String> {
        let id = find(backend, vm).id;
        backend.vm_details(&id).unwrap().nics.into_iter().map(|n| n.switch_name).collect()
    }

    #[test]
    fn a_folder_switch_is_only_for_its_folder() {
        let b = DemoBackend::instant();
        // "Web tier" belongs to Lab/Web.
        assert_eq!(switch(&b, "Web tier").folder(), "Lab/Web");
        let inside = find(&b, "Lab/Web/Frontend");
        let outside = find(&b, "Lab/Database");
        let top = find(&b, "Ubuntu 24.04");
        run(&b, Action::AddNic { id: inside.id.clone(), switch_name: "Web tier".into() }).unwrap();
        for vm in [&outside, &top] {
            let error = run(&b, Action::AddNic { id: vm.id.clone(), switch_name: "Web tier".into() }).unwrap_err();
            assert!(error.message.contains("Lab/Web"), "{}", error.message);
        }
        // Not by changing an existing adapter either.
        let nic = b.vm_details(&outside.id).unwrap().nics[0].clone();
        let config = NicConfig { switch_name: "Web tier".into(), ..NicConfig::from(&nic) };
        assert!(run(&b, Action::SetNic { id: outside.id.clone(), nic_id: nic.id.clone(), nic_name: nic.name.clone(), config }).is_err());
        // Nor at creation, here or from a template.
        let spec = NewVmSpec { name: "Elsewhere/Box".into(), switch_name: "Web tier".into(), ..NewVmSpec::default() };
        assert!(run(&b, Action::CreateVm(spec.clone())).is_err());
        assert!(run(&b, Action::CreateFromTemplate { template: "T".into(), template_path: String::new(), spec: spec.clone() }).is_err());
        let spec = NewVmSpec { name: "Lab/Web/Deep/Box".into(), ..spec };
        run(&b, Action::CreateVm(spec)).unwrap();

        // Moving the machine out of the folder takes it off the switch.
        assert!(nic_switches(&b, "Lab/Web/Frontend").contains(&"Web tier".to_owned()));
        let moved = run(&b, Action::RenameVm { id: inside.id.clone(), name: inside.name.clone(), new_name: "Lab/Frontend".into() }).unwrap();
        assert_eq!(moved["disconnected"], json!(["Web tier"]));
        assert!(!nic_switches(&b, "Lab/Frontend").contains(&"Web tier".to_owned()));
    }

    #[test]
    fn a_folder_takes_its_switches_along_when_it_moves() {
        let b = DemoBackend::instant();
        let frontend = find(&b, "Lab/Web/Frontend");
        run(&b, Action::AddNic { id: frontend.id.clone(), switch_name: "Web tier".into() }).unwrap();
        let renames: Vec<(String, String)> = b
            .list_vms()
            .unwrap()
            .into_iter()
            .filter_map(|vm| crate::folders::rebase(&vm.name, "Lab", "Office/Lab").map(|name| (vm.id, name)))
            .collect();
        assert_eq!(renames.len(), 4);
        let done = run(&b, Action::RenameMany { title: "Move".into(), renames, folder_move: Some(("Lab".into(), "Office/Lab".into())) }).unwrap();
        // The switch followed, so nothing was cut off.
        assert_eq!(done["disconnected"], json!([]));
        assert_eq!(switch(&b, "Web tier").folder(), "Office/Lab/Web");
        assert!(nic_switches(&b, "Office/Lab/Web/Frontend").contains(&"Web tier".to_owned()));
    }

    #[test]
    fn giving_a_switch_to_a_folder_disconnects_everyone_else() {
        let b = DemoBackend::instant();
        let lab = switch(&b, "Isolated Lab");
        assert!(lab.folder().is_empty());
        let users: Vec<String> = b
            .list_vms()
            .unwrap()
            .into_iter()
            .filter(|vm| nic_switches(&b, &vm.name).contains(&"Isolated Lab".to_owned()))
            .map(|vm| vm.name)
            .collect();
        assert!(!users.is_empty(), "the demo connects a machine to this switch");
        let notes = notes_with_folder(&lab.notes, "Games");
        let done = run(&b, Action::SetSwitchNotes { id: lab.id.clone(), name: lab.name.clone(), notes }).unwrap();
        let cut: Vec<String> = serde_json::from_value(done["disconnected_vms"].clone()).unwrap();
        assert_eq!(cut, users.iter().filter(|name| !name.starts_with("Games/")).cloned().collect::<Vec<_>>());
        assert_eq!(switch(&b, "Isolated Lab").folder(), "Games");
        // Back to everyone: nobody is cut off by that.
        let done = run(&b, Action::SetSwitchNotes { id: lab.id.clone(), name: lab.name, notes: String::new() }).unwrap();
        assert_eq!(done["disconnected_vms"], json!([]));
    }

    #[test]
    fn resetting_switches_leaves_the_standard_set() {
        let b = DemoBackend::instant();
        let all = b.switches().unwrap();
        let default_id = switch(&b, "Default Switch").id;
        // Everything is asked to go, even Windows' own switch and WSL's.
        // Those two stay: Windows and WSL depend on them.
        let remove: Vec<(String, String)> = all.iter().map(|s| (s.id.clone(), s.name.clone())).collect();
        let ensure = vec![("This PC only".to_owned(), SwitchKind::Internal), ("Isolated".to_owned(), SwitchKind::Private)];
        run(&b, Action::ResetSwitches { remove, ensure: ensure.clone(), reconnect_to: "Default Switch".into() }).unwrap();
        let mut names: Vec<String> = b.switches().unwrap().into_iter().map(|s| s.name).collect();
        names.sort();
        assert_eq!(names, ["Default Switch", "Isolated", "This PC only", "WSL (Hyper-V firewall)"]);
        assert_eq!(switch(&b, "Default Switch").id, default_id);
        // Machines of the removed switches were moved over, none left dangling.
        for vm in b.list_vms().unwrap() {
            for name in nic_switches(&b, &vm.name) {
                assert!(name.is_empty() || name == "Default Switch", "{}: {name}", vm.name);
            }
        }
        // Doing it again changes nothing.
        run(&b, Action::ResetSwitches { remove: vec![], ensure, reconnect_to: String::new() }).unwrap();
        assert_eq!(b.switches().unwrap().len(), 4);
    }

    #[test]
    fn a_setup_disc_comes_with_an_unattended_machine_and_can_be_removed() {
        let b = DemoBackend::instant();
        let spec = NewVmSpec {
            name: "Easy/Windows 11".into(),
            iso_path: r"C:\ISO\Win11.iso".into(),
            unattend: Some(Unattend {
                os: UnattendOs::WindowsPro,
                user: "Sam".into(),
                password: "pw".into(),
                computer_name: "WINDOWS-11".into(),
                media_language: "en-US".into(),
                locale: "en-US".into(),
                time_zone: "UTC".into(),
            }),
            ..NewVmSpec::default()
        };
        let id = run(&b, Action::CreateVm(spec)).unwrap()["id"].as_str().unwrap().to_owned();
        let discs = |b: &DemoBackend| -> Vec<String> { b.vm_details(&id).unwrap().dvds.into_iter().map(|d| d.path).collect() };
        assert_eq!(discs(&b).iter().filter(|path| crate::media::is_setup_disc(path)).count(), 1);
        assert_eq!(discs(&b).len(), 2);
        run(&b, Action::RemoveSetupDisc { id: id.clone(), name: "Easy/Windows 11".into() }).unwrap();
        assert_eq!(discs(&b), [r"C:\ISO\Win11.iso".to_owned()]);
        assert!(run(&b, Action::RemoveSetupDisc { id: id.clone(), name: String::new() }).is_err());
    }

    #[test]
    fn full_templates_need_a_machine_that_is_off() {
        let b = DemoBackend::instant();
        let running = find(&b, "TestOne/Test");
        let capture = |vm: &VmSummary| Action::CaptureTemplate {
            id: vm.id.clone(),
            name: vm.name.clone(),
            template: "Base".into(),
            path: r"C:\Templates\Base".into(),
            replace: false,
        };
        assert!(run(&b, capture(&running)).is_err());
        let off = find(&b, "TestOne/TestTwo");
        let done = run(&b, capture(&off)).unwrap();
        assert!(done["size"].as_u64().unwrap() > 0);
        // A machine made from it is a new one, with its own identity.
        let before = b.list_vms().unwrap().len();
        let spec = NewVmSpec { name: "Copies/One".into(), processor_count: 6, ..NewVmSpec::default() };
        let made = run(&b, Action::CreateFromTemplate { template: "Base".into(), template_path: r"C:\Templates\Base".into(), spec }).unwrap();
        let id = made["id"].as_str().unwrap();
        assert_ne!(id, off.id);
        assert_eq!(b.list_vms().unwrap().len(), before + 1);
        assert_eq!(find(&b, "Copies/One").processor_count, 6);
        run(&b, Action::DeleteTemplate { template: "Base".into(), path: r"C:\Templates\Base".into() }).unwrap();
    }

    #[test]
    fn the_switch_of_another_program_cannot_be_removed_or_changed() {
        let b = DemoBackend::instant();
        let wsl = switch(&b, "WSL (Hyper-V firewall)");
        assert_eq!(wsl.owner(), Some("WSL"));
        let refused = [
            Action::RemoveSwitch { id: wsl.id.clone(), name: wsl.name.clone() },
            Action::RenameSwitch { id: wsl.id.clone(), name: wsl.name.clone(), new_name: "Mine".into() },
            Action::SetSwitchNotes { id: wsl.id.clone(), name: wsl.name.clone(), notes: "[Super-V folder: Lab]".into() },
        ];
        for action in refused {
            let error = run(&b, action).unwrap_err();
            assert!(error.message.contains("belongs to WSL"), "{}", error.message);
        }
        // A reset that names it removes everything else that was named.
        let lab = switch(&b, "Isolated Lab");
        let remove = vec![(wsl.id.clone(), wsl.name.clone()), (lab.id, lab.name)];
        run(&b, Action::ResetSwitches { remove, ensure: vec![], reconnect_to: String::new() }).unwrap();
        let names: Vec<String> = b.switches().unwrap().into_iter().map(|s| s.name).collect();
        assert!(names.contains(&wsl.name) && !names.contains(&"Isolated Lab".to_owned()), "{names:?}");
        assert_eq!(switch(&b, "WSL (Hyper-V firewall)"), wsl);
    }

    #[test]
    fn a_download_can_be_cancelled() {
        let b = DemoBackend::instant();
        let cancel = crate::fetch::CancelFlag::default();
        let fetch = Action::FetchImage { source: "debian".into(), language: String::new(), folder: r"C:\Images".into(), cancel: cancel.clone() };
        let done = run(&b, fetch.clone()).unwrap();
        assert!(done["path"].as_str().unwrap().ends_with("-amd64-netinst.iso"));
        assert_eq!(done["fingerprint"], "DF9B9C49EAA9298432589D76DA87E80D6294BE9B");
        assert_eq!(done["vouched"], "signature");
        cancel.cancel();
        assert_eq!(run(&b, fetch).unwrap_err().message, crate::fetch::CANCELLED);
        let unknown = Action::FetchImage { source: "nope".into(), language: String::new(), folder: String::new(), cancel: Default::default() };
        assert!(run(&b, unknown).is_err());

        // A file of one's own is compared with what Microsoft publishes.
        let check = |path: &str| run(&b, Action::CheckImage { path: path.into(), cancel: Default::default() }).unwrap();
        assert_eq!(check(r"C:\ISO\Win11_26H2_English_x64.iso")["matched"], true);
        assert_eq!(check(r"C:\ISO\other.iso")["matched"], false);
        let stopped = crate::fetch::CancelFlag::default();
        stopped.cancel();
        assert!(run(&b, Action::CheckImage { path: "x.iso".into(), cancel: stopped }).is_err());

        // A Windows image comes from Microsoft, in the language asked for,
        // and nothing claims that a signature vouches for it.
        let windows = Action::FetchImage {
            source: "windows-server-2022".into(),
            language: "fr-fr".into(),
            folder: r"C:\Images".into(),
            cancel: Default::default(),
        };
        assert_eq!(windows.title(), "Download Windows Server 2022 (evaluation) from Microsoft");
        let done = run(&b, windows).unwrap();
        assert!(done["file_name"].as_str().unwrap().ends_with("_fr-fr.iso"));
        assert_eq!(done["vouched"], "microsoft");
        assert_eq!(done["signer"], "");
    }

    #[test]
    fn import_adds_one_vm() {
        let b = DemoBackend::instant();
        let before = b.list_vms().unwrap().len();
        let switches = b.switches().unwrap().len();
        run(&b, Action::ImportVm { path: r"D:\Exports\Legacy App".into(), mode: ImportMode::Copy }).unwrap();
        assert_eq!(b.list_vms().unwrap().len(), before + 1);
        assert_eq!(find(&b, "Legacy App").state, VmState::Off);
        assert_eq!(b.switches().unwrap().len(), switches, "host state survives an import");
    }

    #[test]
    fn checkpoint_tree_edits() {
        let b = DemoBackend::instant();
        let vm = find(&b, "TestOne/Test");
        let details = b.vm_details(&vm.id).unwrap();
        assert_eq!(details.checkpoints.len(), 3);
        let root = details.checkpoints.iter().find(|c| c.parent_id.is_empty()).unwrap().clone();

        run(&b, Action::Checkpoint { id: vm.id.clone(), name: vm.name.clone(), checkpoint_name: "Mine".into() }).unwrap();
        let details = b.vm_details(&vm.id).unwrap();
        let mine = details.checkpoints.iter().find(|c| c.name == "Mine").unwrap();
        assert_eq!(details.current_checkpoint_id, mine.id);

        // Deleting the root alone re-parents its children to the top level.
        run(&b, Action::DeleteCheckpoint { id: vm.id.clone(), checkpoint_id: root.id.clone(), checkpoint_name: root.name.clone(), include_children: false }).unwrap();
        let details = b.vm_details(&vm.id).unwrap();
        assert_eq!(details.checkpoints.len(), 3);
        assert_eq!(details.checkpoints.iter().filter(|c| c.parent_id.is_empty()).count(), 2);

        // Deleting a subtree removes descendants and moves "now" up.
        let top = details.checkpoints.iter().find(|c| c.name == "Before driver update").unwrap().clone();
        run(&b, Action::DeleteCheckpoint { id: vm.id.clone(), checkpoint_id: top.id, checkpoint_name: top.name, include_children: true }).unwrap();
        let details = b.vm_details(&vm.id).unwrap();
        assert_eq!(details.checkpoints.len(), 1);
        assert_eq!(details.current_checkpoint_id, "");
    }

    #[test]
    fn gpu_setup_requires_off_and_adjusts_settings() {
        let b = DemoBackend::instant();
        let gpu = b.host_gpus().unwrap().into_iter().find(HostGpu::looks_discrete).unwrap();
        let setup = GpuSetup { instance_path: gpu.instance_path.clone(), pnp_device_id: gpu.pnp_device_id, resource_percent: 50, install_drivers: true };

        let running = find(&b, "TestOne/Test");
        let err = run(&b, Action::EnableGpu { id: running.id, name: running.name, setup: setup.clone() }).unwrap_err();
        assert!(err.message.contains("turned off"), "{}", err.message);

        let off = find(&b, "TestOne/TestTwo");
        let result = run(&b, Action::EnableGpu { id: off.id.clone(), name: off.name.clone(), setup }).unwrap();
        assert!(result["driver"].as_str().unwrap().contains("RTX"));
        assert_eq!(result["changes"].as_array().unwrap().len(), 1, "Save stop action is changed");
        let details = b.vm_details(&off.id).unwrap();
        assert_eq!(details.gpu.adapters.len(), 1);
        assert_eq!(details.gpu.adapters[0].instance_path, gpu.instance_path);
        assert_eq!(details.gpu.high_mmio, 32 * GB);
        assert_eq!(details.general.automatic_stop_action, "ShutDown");

        run(&b, Action::DisableGpu { id: off.id.clone(), name: off.name }).unwrap();
        assert!(b.vm_details(&off.id).unwrap().gpu.adapters.is_empty());
    }

    #[test]
    fn discrete_gpu_heuristic() {
        let gpus = demo_gpus();
        assert!(gpus[0].looks_discrete());
        assert!(!gpus[1].looks_discrete(), "integrated Radeon is not discrete");
    }

    #[test]
    fn removing_a_switch_disconnects_adapters() {
        let b = DemoBackend::instant();
        let switch = b.switches().unwrap().into_iter().find(|s| s.name == "Isolated Lab").unwrap();
        let vm = find(&b, "Lab/Database");
        assert_eq!(b.vm_details(&vm.id).unwrap().nics[0].switch_name, "Isolated Lab");
        run(&b, Action::RemoveSwitch { id: switch.id, name: switch.name }).unwrap();
        assert_eq!(b.vm_details(&vm.id).unwrap().nics[0].switch_name, "");
    }
}
