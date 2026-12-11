//! Data model shared by the UI and every backend.
//!
//! All structs are `#[serde(default)]` and the PowerShell bridge strips JSON
//! nulls before deserializing, so a missing or null property simply falls
//! back to the field default instead of failing the whole call.

use serde::{Deserialize, Serialize};

/// Simplified Hyper-V virtual machine state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum VmState {
    Running,
    #[default]
    Off,
    Paused,
    Saved,
    Starting,
    Stopping,
    Saving,
    Pausing,
    Resuming,
    Resetting,
    Other,
}

impl From<String> for VmState {
    fn from(s: String) -> Self {
        // Hyper-V appends "Critical" to states when storage is unreachable.
        let s = s.strip_suffix("Critical").unwrap_or(&s);
        match s {
            "Running" => Self::Running,
            "Off" | "ForceShutdown" => Self::Off,
            "Paused" => Self::Paused,
            "Saved" | "FastSaved" | "Hibernated" => Self::Saved,
            "Starting" => Self::Starting,
            "Stopping" => Self::Stopping,
            "Saving" | "FastSaving" => Self::Saving,
            "Pausing" => Self::Pausing,
            "Resuming" => Self::Resuming,
            "Reset" | "ForceReboot" => Self::Resetting,
            _ => Self::Other,
        }
    }
}

impl From<VmState> for String {
    fn from(s: VmState) -> Self {
        s.label().to_owned()
    }
}

impl VmState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => t!("Running"),
            Self::Off => t!("Off"),
            Self::Paused => t!("Paused"),
            Self::Saved => t!("Saved"),
            Self::Starting => t!("Starting"),
            Self::Stopping => t!("Stopping"),
            Self::Saving => t!("Saving"),
            Self::Pausing => t!("Pausing"),
            Self::Resuming => t!("Resuming"),
            Self::Resetting => t!("Resetting"),
            Self::Other => t!("Unknown"),
        }
    }

    /// The VM has a live worker process (it holds memory and devices).
    pub fn is_active(self) -> bool {
        !matches!(self, Self::Off | Self::Saved | Self::Other)
    }

    pub fn is_transitional(self) -> bool {
        matches!(
            self,
            Self::Starting
                | Self::Stopping
                | Self::Saving
                | Self::Pausing
                | Self::Resuming
                | Self::Resetting
        )
    }

    pub fn can_start(self) -> bool {
        matches!(self, Self::Off | Self::Saved)
    }
    pub fn can_turn_off(self) -> bool {
        matches!(
            self,
            Self::Running | Self::Paused | Self::Starting | Self::Stopping
        )
    }
    pub fn can_shut_down(self) -> bool {
        self == Self::Running
    }
    pub fn can_save(self) -> bool {
        matches!(self, Self::Running | Self::Paused)
    }
    pub fn can_pause(self) -> bool {
        self == Self::Running
    }
    pub fn can_resume(self) -> bool {
        self == Self::Paused
    }
    pub fn can_reset(self) -> bool {
        matches!(self, Self::Running | Self::Paused)
    }
    pub fn can_checkpoint(self) -> bool {
        matches!(self, Self::Running | Self::Off | Self::Paused | Self::Saved)
    }
}

/// Whether a guest takes an enhanced session right now: a sign-in to the
/// guest's own remote desktop service, carried by Hyper-V, which is what
/// brings the shared clipboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "u32", into = "u32")]
pub enum EnhancedSession {
    /// Hyper-V did not say.
    #[default]
    Unknown,
    /// The guest is up and listening.
    Available,
    /// Not at the moment: the guest is still starting, is shutting down, or
    /// has nothing that could answer.
    Unavailable,
    /// Turned off in the host's settings.
    NotAllowed,
}

impl From<u32> for EnhancedSession {
    /// From `Msvm_ComputerSystem.EnhancedSessionModeState`.
    fn from(state: u32) -> Self {
        match state {
            2 => Self::Available,
            3 => Self::NotAllowed,
            6 => Self::Unavailable,
            _ => Self::Unknown,
        }
    }
}

impl From<EnhancedSession> for u32 {
    fn from(state: EnhancedSession) -> Self {
        match state {
            EnhancedSession::Unknown => 0,
            EnhancedSession::Available => 2,
            EnhancedSession::NotAllowed => 3,
            EnhancedSession::Unavailable => 6,
        }
    }
}

impl EnhancedSession {
    /// Worth asking the guest for one.
    pub fn worth_trying(self) -> bool {
        matches!(self, Self::Available | Self::Unknown)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostInfo {
    pub computer_name: String,
    pub os_caption: String,
    pub os_build: String,
    /// The process token has the Administrators group enabled.
    pub is_admin: bool,
    pub is_hyperv_admin: bool,
    /// The Hyper-V PowerShell module is installed.
    pub module_available: bool,
    /// Hyper-V answered a management query.
    pub accessible: bool,
    /// Why Hyper-V is not accessible, when it is not.
    pub error: String,
    pub logical_processors: u32,
    pub memory_capacity: u64,
    pub memory_available: u64,
    pub default_vm_path: String,
    pub default_vhd_path: String,
    pub enhanced_session_mode: bool,
    pub numa_spanning: bool,
    /// Regional format of the host, such as "fr-FR".
    pub culture: String,
    /// Windows time zone of the host, such as "Romance Standard Time".
    pub time_zone: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VmSummary {
    pub id: String,
    /// Full name, including the folder path (`Folder/Sub/Name`).
    pub name: String,
    pub state: VmState,
    pub status: String,
    pub cpu_usage: u32,
    pub memory_assigned: u64,
    pub memory_demand: u64,
    pub memory_startup: u64,
    pub dynamic_memory: bool,
    pub uptime_secs: u64,
    pub generation: u32,
    pub version: String,
    pub processor_count: u32,
    pub notes: String,
    pub heartbeat: String,
    pub ip_addresses: Vec<String>,
    /// Unix timestamp (seconds).
    pub created: i64,
    pub has_checkpoints: bool,
    /// Whether the guest takes an enhanced session right now.
    pub enhanced_session: EnhancedSession,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProcessorSettings {
    pub count: u32,
    pub nested_virtualization: bool,
    /// Percent of the assigned processors reserved for this VM.
    pub reserve: u32,
    /// Percent of the assigned processors this VM may use.
    pub maximum: u32,
    pub relative_weight: u32,
    pub compatibility_for_migration: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemorySettings {
    pub startup: u64,
    pub dynamic: bool,
    pub minimum: u64,
    pub maximum: u64,
    /// Dynamic memory buffer, percent.
    pub buffer: u32,
    /// Memory weight, 0..=100.
    pub priority: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BootEntry {
    /// `Drive`, `Network` or `File` on generation 2; `CD`, `IDE`,
    /// `LegacyNetworkAdapter` or `Floppy` on generation 1.
    pub kind: String,
    pub description: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FirmwareSettings {
    /// Generation 2 only.
    pub secure_boot: bool,
    /// Generation 2 only.
    pub secure_boot_template: String,
    pub boot_order: Vec<BootEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecuritySettings {
    pub tpm_enabled: bool,
    pub shielded: bool,
    pub encrypt_state: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSettings {
    pub notes: String,
    /// `Nothing`, `StartIfRunning` or `Start`.
    pub automatic_start_action: String,
    pub automatic_start_delay: u32,
    /// `TurnOff`, `Save` or `ShutDown`.
    pub automatic_stop_action: String,
    /// `Disabled`, `Production`, `ProductionOnly` or `Standard`.
    pub checkpoint_type: String,
    pub automatic_checkpoints: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VhdInfo {
    pub path: String,
    /// `VHD`, `VHDX` or `VHDSet`.
    pub format: String,
    /// `Dynamic`, `Fixed` or `Differencing`.
    pub kind: String,
    /// Virtual size in bytes.
    pub size: u64,
    /// Size of the file on the host in bytes.
    pub file_size: u64,
    pub minimum_size: u64,
    pub parent_path: String,
    pub attached: bool,
    pub fragmentation: u32,
}

/// Location of a drive on a VM controller.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct DriveSlot {
    /// `IDE` or `SCSI`.
    pub controller_type: String,
    pub controller_number: u32,
    pub controller_location: u32,
}

impl DriveSlot {
    pub fn label(&self) -> String {
        format!(
            "{} {}:{}",
            self.controller_type, self.controller_number, self.controller_location
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiskDrive {
    #[serde(flatten)]
    pub slot: DriveSlot,
    /// Empty for pass-through disks.
    pub path: String,
    /// Host disk number for pass-through disks.
    pub disk_number: Option<u32>,
    pub vhd: Option<VhdInfo>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DvdDrive {
    #[serde(flatten)]
    pub slot: DriveSlot,
    /// Empty when no media is inserted.
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Nic {
    pub id: String,
    pub name: String,
    /// Empty when not connected.
    pub switch_name: String,
    pub mac_address: String,
    pub dynamic_mac: bool,
    pub mac_spoofing: bool,
    /// `None` when untagged.
    pub vlan_id: Option<u32>,
    pub ip_addresses: Vec<String>,
    pub status: String,
    pub legacy: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IntegrationService {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub status: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Checkpoint {
    pub id: String,
    pub name: String,
    /// Empty for root checkpoints.
    pub parent_id: String,
    /// Unix timestamp (seconds).
    pub created: i64,
    pub kind: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuAdapter {
    /// Host GPU this partition is bound to. Empty means "first available".
    pub instance_path: String,
    pub max_vram: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuState {
    pub adapters: Vec<GpuAdapter>,
    pub guest_controlled_cache_types: bool,
    pub low_mmio: u64,
    pub high_mmio: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VmDetails {
    pub id: String,
    pub generation: u32,
    pub path: String,
    pub config_location: String,
    pub snapshot_location: String,
    pub smart_paging_path: String,
    pub general: GeneralSettings,
    pub processor: ProcessorSettings,
    pub memory: MemorySettings,
    pub firmware: FirmwareSettings,
    pub security: SecuritySettings,
    pub scsi_controllers: u32,
    pub disks: Vec<DiskDrive>,
    pub dvds: Vec<DvdDrive>,
    pub nics: Vec<Nic>,
    pub integration_services: Vec<IntegrationService>,
    pub checkpoints: Vec<Checkpoint>,
    /// The checkpoint the VM's current state descends from. Empty if none.
    pub current_checkpoint_id: String,
    pub gpu: GpuState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SwitchKind {
    External,
    Internal,
    #[default]
    Private,
}

impl SwitchKind {
    pub const ALL: [Self; 3] = [Self::External, Self::Internal, Self::Private];

    /// What the switch reaches, in plain words. Hyper-V's own terms say
    /// little about that; see [`Self::hyperv_term`].
    pub fn label(self) -> &'static str {
        match self {
            Self::External => t!("Bridged"),
            Self::Internal => t!("This PC only"),
            Self::Private => t!("Isolated"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::External => t!("Virtual machines appear on your network like computers of their own, through one of this PC's network adapters."),
            Self::Internal => t!("Virtual machines reach each other and this PC, but not the internet or your network."),
            Self::Private => t!("Virtual machines reach each other and nothing else, not even this PC."),
        }
    }

    /// What Hyper-V calls this kind of switch.
    pub fn hyperv_term(self) -> &'static str {
        match self {
            Self::External => t!("External"),
            Self::Internal => t!("Internal"),
            Self::Private => t!("Private"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VSwitch {
    pub id: String,
    pub name: String,
    pub kind: SwitchKind,
    /// Description of the bound physical adapter (external switches).
    pub net_adapter: String,
    pub allow_management_os: bool,
    pub notes: String,
    /// Who made this switch for its own use, if it was not made for virtual
    /// machines: "WSL", or "Windows" for Windows Sandbox, containers and
    /// the like. Empty for an ordinary switch.
    pub managed_by: String,
}

/// The id Windows gives its built-in "Default Switch" on every PC.
pub const DEFAULT_SWITCH_ID: &str = "c08cb7b8-9b3c-408e-8e30-5e16a3aeb444";
pub const DEFAULT_SWITCH_NAME: &str = "Default Switch";

const SWITCH_FOLDER_OPEN: &str = "[Super-V folder: ";

fn switch_folder_line(line: &str) -> Option<&str> {
    line.trim().strip_prefix(SWITCH_FOLDER_OPEN)?.strip_suffix(']')
}

/// The notes of a switch with its folder line replaced, or removed if
/// `folder` is empty. What the user wrote in the notes is kept.
pub fn notes_with_folder(notes: &str, folder: &str) -> String {
    let mut text = notes
        .lines()
        .filter(|line| switch_folder_line(line).is_none())
        .collect::<Vec<_>>()
        .join("\r\n")
        .trim_end()
        .to_owned();
    let folder = crate::folders::normalize(folder);
    if !folder.is_empty() {
        if !text.is_empty() {
            text.push_str("\r\n");
        }
        text.push_str(&format!("{SWITCH_FOLDER_OPEN}{folder}]"));
    }
    text
}

impl VSwitch {
    /// The folder this switch belongs to. Empty for a switch that every
    /// virtual machine may use. The folder is kept in the switch's notes in
    /// Hyper-V, so it survives without this application's settings.
    pub fn folder(&self) -> String {
        self.notes
            .lines()
            .find_map(switch_folder_line)
            .map(crate::folders::normalize)
            .unwrap_or_default()
    }

    /// The notes without the folder line.
    pub fn user_notes(&self) -> String {
        notes_with_folder(&self.notes, "")
    }

    /// Whether a virtual machine in `vm_folder` may use this switch: it
    /// must be in the switch's folder or in a folder below it.
    pub fn usable_in(&self, vm_folder: &str) -> bool {
        crate::folders::is_within(vm_folder, &self.folder())
    }

    /// Windows' own switch, which shares the PC's internet connection.
    pub fn is_default(&self) -> bool {
        self.id.eq_ignore_ascii_case(DEFAULT_SWITCH_ID) || self.name == DEFAULT_SWITCH_NAME
    }

    /// Who this switch belongs to, if not to the user: the Windows
    /// Subsystem for Linux, or Windows itself. Such a switch is recognised
    /// by its name even when Windows did not say whose it is.
    pub fn owner(&self) -> Option<&str> {
        if self.name == "WSL" || self.name.starts_with("WSL (") {
            Some("WSL")
        } else if !self.managed_by.is_empty() {
            Some(&self.managed_by)
        } else if self.is_default() {
            Some("Windows")
        } else {
            None
        }
    }

    /// A switch this application never removes, renames or restricts:
    /// whatever made it depends on it. Without its switch, WSL has no
    /// network until it is restarted.
    pub fn is_protected(&self) -> bool {
        self.owner().is_some()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostNetAdapter {
    pub name: String,
    pub description: String,
    pub status: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostGpu {
    pub name: String,
    pub vendor: String,
    pub driver_version: String,
    /// Dedicated video memory in bytes (0 when unknown).
    pub vram: u64,
    pub pnp_device_id: String,
    /// GPU-P instance path; empty when the GPU cannot be partitioned.
    pub instance_path: String,
    pub partitionable: bool,
}

impl HostGpu {
    /// Heuristic used to preselect "the" discrete GPU.
    pub fn looks_discrete(&self) -> bool {
        let n = self.name.to_ascii_lowercase();
        if n.contains("nvidia") || n.contains("geforce") || n.contains("quadro") {
            return true;
        }
        if n.contains("radeon rx") || n.contains("radeon pro") || n.contains("arc") {
            return true;
        }
        // Integrated adapters report little or no dedicated memory.
        self.vram >= 3 * 1024 * 1024 * 1024
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuestEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Unix timestamp (seconds).
    pub modified: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuestListing {
    /// Normalized path that was listed. Empty means "list of drives".
    pub path: String,
    pub entries: Vec<GuestEntry>,
}

/// A volume that appeared on the host after mounting a virtual disk.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MountedVolume {
    /// Root path such as `E:\`.
    pub root: String,
    pub label: String,
    pub file_system: String,
    pub size: u64,
}

/// RGBA thumbnail of a VM's screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Credentials used for PowerShell Direct sessions into a guest. Kept in
/// memory only; never persisted.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GuestCredential {
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for GuestCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuestCredential")
            .field("user", &self.user)
            .field("password", &"<redacted>")
            .finish()
    }
}

// ---------------------------------------------------------------------------
// Requests

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum NewDisk {
    /// Create a new dynamically expanding VHDX of this size (bytes).
    Create { size: u64 },
    /// Attach an existing virtual disk.
    Existing { path: String },
    None,
}

/// Which installer the answers of an unattended installation are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnattendOs {
    WindowsPro,
    WindowsHome,
    /// A Windows image that holds a single edition and takes no key: an
    /// evaluation image, or one for volume licences.
    WindowsEvaluation,
    Ubuntu,
}

impl UnattendOs {
    pub fn is_windows(self) -> bool {
        self != Self::Ubuntu
    }
}

/// The answers to an installer's questions, so that it does not ask them.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Unattend {
    pub os: UnattendOs,
    /// The account to create.
    pub user: String,
    /// Kept in memory until the setup disc is written; never sent anywhere
    /// else and never saved with a template.
    #[serde(skip)]
    pub password: String,
    /// Network name of the new computer.
    pub computer_name: String,
    /// Language of a Windows installation image, such as "en-US".
    pub media_language: String,
    /// Regional format and keyboard, such as "fr-FR".
    pub locale: String,
    /// Windows time zone. Empty to keep the installer's default.
    pub time_zone: String,
}

impl std::fmt::Debug for Unattend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Unattend")
            .field("os", &self.os)
            .field("user", &self.user)
            .field("password", &"<redacted>")
            .field("computer_name", &self.computer_name)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewVmSpec {
    /// Full name including the folder path.
    pub name: String,
    pub generation: u32,
    pub processor_count: u32,
    pub memory_startup: u64,
    pub dynamic_memory: bool,
    /// Empty for "not connected".
    pub switch_name: String,
    /// Empty to use the host default location.
    pub base_path: String,
    pub disk: NewDisk,
    /// Installation media. Empty for none.
    pub iso_path: String,
    pub secure_boot: bool,
    /// `MicrosoftWindows`, `MicrosoftUEFICertificateAuthority`, …
    pub secure_boot_template: String,
    pub tpm: bool,
    pub nested_virtualization: bool,
    pub automatic_checkpoints: bool,
    pub start_after_creation: bool,
    /// Install the operating system without asking questions.
    pub unattend: Option<Unattend>,
}

impl Default for NewVmSpec {
    /// A modest generation 2 machine; what a template file that lacks a
    /// field falls back to.
    fn default() -> Self {
        Self {
            name: String::new(),
            generation: 2,
            processor_count: 2,
            memory_startup: 4 * crate::util::GB,
            dynamic_memory: true,
            switch_name: String::new(),
            base_path: String::new(),
            disk: NewDisk::Create { size: 127 * crate::util::GB },
            iso_path: String::new(),
            secure_boot: true,
            secure_boot_template: "MicrosoftWindows".into(),
            tpm: false,
            nested_virtualization: false,
            automatic_checkpoints: false,
            start_after_creation: false,
            unattend: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImportMode {
    /// Register the VM where its files already are, keeping its ID.
    #[default]
    Register,
    /// Copy the files to this host's folders, keeping its ID.
    Restore,
    /// Copy the files and give the VM a new ID.
    Copy,
}

impl ImportMode {
    pub const ALL: [Self; 3] = [Self::Register, Self::Restore, Self::Copy];

    pub fn label(self) -> &'static str {
        match self {
            Self::Register => t!("Register in place"),
            Self::Restore => t!("Restore (copy files, keep ID)"),
            Self::Copy => t!("Copy (copy files, new ID)"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VhdKind {
    #[default]
    Dynamic,
    Fixed,
    Differencing,
}

impl VhdKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Dynamic => t!("Dynamically expanding"),
            Self::Fixed => t!("Fixed size"),
            Self::Differencing => t!("Differencing"),
        }
    }
}

/// Desired network adapter configuration.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NicConfig {
    /// Empty to disconnect.
    pub switch_name: String,
    pub vlan_id: Option<u32>,
    pub dynamic_mac: bool,
    /// Used when `dynamic_mac` is false. 12 hex digits.
    pub mac_address: String,
    pub mac_spoofing: bool,
}

impl From<&Nic> for NicConfig {
    fn from(n: &Nic) -> Self {
        Self {
            switch_name: n.switch_name.clone(),
            vlan_id: n.vlan_id,
            dynamic_mac: n.dynamic_mac,
            mac_address: n.mac_address.clone(),
            mac_spoofing: n.mac_spoofing,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GpuSetup {
    /// GPU-P instance path of the host GPU. Empty lets Hyper-V choose.
    pub instance_path: String,
    /// PnP device ID of the host GPU, used to locate its driver files.
    pub pnp_device_id: String,
    /// Share of the GPU's resources the VM may use, 10..=100.
    pub resource_percent: u32,
    /// Copy the host's GPU driver into the (Windows) guest's system disk.
    pub install_drivers: bool,
}
