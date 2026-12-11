//! Backend abstraction: everything the UI can ask of a hypervisor.
//!
//! Queries are plain methods. Every mutation is an [`Action`] value, which
//! gives the UI one uniform way to run, title, track and report operations.

pub mod hyperv;
pub mod mock;
pub mod ps_host;

use crate::console::{Console, Request, Waker};
use crate::folders;
use crate::model::*;
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Error {
    pub message: String,
}

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// Progress report of a running action.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    /// 0..=100, or `None` when indeterminate.
    pub percent: Option<u8>,
    pub message: String,
}

pub type ProgressFn<'a> = &'a mut dyn FnMut(Progress);

pub trait Backend: Send + Sync + 'static {
    fn host_info(&self) -> Result<HostInfo>;
    fn list_vms(&self) -> Result<Vec<VmSummary>>;
    fn vm_details(&self, id: &str) -> Result<VmDetails>;
    fn switches(&self) -> Result<Vec<VSwitch>>;
    fn net_adapters(&self) -> Result<Vec<HostNetAdapter>>;
    fn vhd_info(&self, path: &str) -> Result<VhdInfo>;
    /// Screen thumbnail of a running VM. `Ok(None)` when unavailable.
    fn thumbnail(&self, id: &str, width: u32, height: u32) -> Result<Option<Thumbnail>>;
    fn host_gpus(&self) -> Result<Vec<HostGpu>>;
    /// Lists a directory inside the guest over PowerShell Direct. An empty
    /// path lists the guest's drives.
    fn guest_list(&self, id: &str, cred: &GuestCredential, path: &str) -> Result<GuestListing>;
    /// Runs a mutation. Blocks until it finishes.
    fn execute(&self, action: &Action, progress: ProgressFn<'_>) -> Result<Value>;
    /// Opens the integrated console of a VM. Returns at once; connecting
    /// happens in the background and is reported through the console. Call
    /// on the thread that handles the application's window messages: an
    /// enhanced session keeps its shared clipboard there.
    fn open_console(&self, id: &str, wake: Waker, request: Request) -> Console;
    /// Short human readable name ("Hyper-V", "Demo").
    fn label(&self) -> &'static str;
}

/// Every mutating operation the application can perform.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Action {
    // Power
    Start { id: String, name: String },
    TurnOff { id: String, name: String },
    ShutDown { id: String, name: String },
    Save { id: String, name: String },
    Pause { id: String, name: String },
    Resume { id: String, name: String },
    Reset { id: String, name: String },
    DeleteSavedState { id: String, name: String },
    Connect { id: String, name: String },

    // Lifecycle
    CreateVm(NewVmSpec),
    RenameVm { id: String, name: String, new_name: String },
    /// Renames several VMs at once (folder rename / move).
    /// `folder_move` names the folder that was renamed or moved (from, to),
    /// so that its switches follow it.
    RenameMany { title: String, renames: Vec<(String, String)>, folder_move: Option<(String, String)> },
    DeleteVm { id: String, name: String, delete_disks: bool },
    ExportVm { id: String, name: String, path: String },
    ImportVm { path: String, mode: ImportMode },
    /// Downloads an installation image from the catalog into `folder` and
    /// verifies it against its signed checksum. See [`crate::fetch`].
    FetchImage { source: String, language: String, folder: String, cancel: crate::fetch::CancelFlag },
    /// Compare a Windows image the user already has with the checksums
    /// Microsoft publishes on its download pages.
    CheckImage { path: String, cancel: crate::fetch::CancelFlag },
    /// Removes the disc with the answers of an unattended installation.
    RemoveSetupDisc { id: String, name: String },

    // Templates
    /// Saves a full copy of a virtual machine in `path`.
    CaptureTemplate { id: String, name: String, template: String, path: String, replace: bool },
    DeleteTemplate { template: String, path: String },
    /// Creates a virtual machine as a copy of the full template in
    /// `template_path`. Of `spec`, the name, location, processors, memory,
    /// switch and start option are applied; the rest describes the template.
    CreateFromTemplate { template: String, template_path: String, spec: NewVmSpec },

    // Checkpoints
    Checkpoint { id: String, name: String, checkpoint_name: String },
    ApplyCheckpoint { id: String, checkpoint_id: String, checkpoint_name: String },
    RenameCheckpoint { id: String, checkpoint_id: String, new_name: String },
    DeleteCheckpoint { id: String, checkpoint_id: String, checkpoint_name: String, include_children: bool },
    ExportCheckpoint { id: String, checkpoint_id: String, checkpoint_name: String, path: String },

    // Settings
    SetProcessor { id: String, settings: ProcessorSettings },
    SetMemory { id: String, settings: MemorySettings },
    SetGeneral { id: String, settings: GeneralSettings },
    SetSecureBoot { id: String, enabled: bool, template: String },
    /// `order` holds indexes into the current boot order.
    SetBootOrder { id: String, order: Vec<usize> },
    SetTpm { id: String, enabled: bool },
    SetIntegrationService { id: String, service_id: String, service_name: String, enabled: bool },

    // Storage
    AddDisk { id: String, path: String },
    RemoveDisk { id: String, slot: DriveSlot },
    AddDvd { id: String, path: String },
    /// An empty path ejects the media.
    SetDvdMedia { id: String, slot: DriveSlot, path: String },
    RemoveDvd { id: String, slot: DriveSlot },
    AddScsiController { id: String },

    // Network
    AddNic { id: String, switch_name: String },
    RemoveNic { id: String, nic_id: String, nic_name: String },
    SetNic { id: String, nic_id: String, nic_name: String, config: NicConfig },

    // Virtual switches
    /// `folder` limits the switch to the virtual machines of that folder
    /// and the folders below it. Empty for a switch that all may use.
    CreateSwitch { name: String, kind: SwitchKind, net_adapter: String, allow_management_os: bool, folder: String },
    SetSwitchNotes { id: String, name: String, notes: String },
    /// Removes the switches in `remove` (id, name), moving their virtual
    /// machines to `reconnect_to`, and creates those in `ensure` that are
    /// missing.
    ResetSwitches { remove: Vec<(String, String)>, ensure: Vec<(String, SwitchKind)>, reconnect_to: String },
    RemoveSwitch { id: String, name: String },
    RenameSwitch { id: String, name: String, new_name: String },

    // Virtual disks
    CreateVhd { path: String, size: u64, kind: VhdKind, parent_path: String },
    ResizeVhd { path: String, size: u64 },
    ConvertVhd { path: String, destination: String, kind: VhdKind },
    CompactVhd { path: String },
    MergeVhd { path: String },
    MountVhd { path: String, read_only: bool },
    DismountVhd { path: String },

    // Host
    SetHostSettings { default_vm_path: String, default_vhd_path: String, enhanced_session_mode: bool },
    RestartElevated,
    OpenPath { path: String },

    // Files
    /// Copies host files into a running guest through the Guest Service
    /// Interface. No credentials needed; works for Linux guests too.
    SendToGuest { id: String, name: String, sources: Vec<String>, destination: String },
    GuestUpload { id: String, cred: GuestCredential, sources: Vec<String>, destination: String },
    GuestDownload { id: String, cred: GuestCredential, sources: Vec<String>, destination: String },
    GuestDelete { id: String, cred: GuestCredential, paths: Vec<String> },
    GuestMkdir { id: String, cred: GuestCredential, path: String },

    // GPU acceleration (advanced)
    EnableGpu { id: String, name: String, setup: GpuSetup },
    UpdateGpuDrivers { id: String, name: String, pnp_device_id: String },
    DisableGpu { id: String, name: String },
}

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

impl Action {
    /// Human readable description shown in the activity list.
    pub fn title(&self) -> String {
        use Action::*;
        let vm = |name: &str| folders::leaf(name);
        match self {
            Start { name, .. } => t!("Start {name}", name = vm(name)),
            TurnOff { name, .. } => t!("Turn off {name}", name = vm(name)),
            ShutDown { name, .. } => t!("Shut down {name}", name = vm(name)),
            Save { name, .. } => t!("Save {name}", name = vm(name)),
            Pause { name, .. } => t!("Pause {name}", name = vm(name)),
            Resume { name, .. } => t!("Resume {name}", name = vm(name)),
            Reset { name, .. } => t!("Reset {name}", name = vm(name)),
            DeleteSavedState { name, .. } => t!("Delete saved state of {name}", name = vm(name)),
            Connect { name, .. } => t!("Connect to {name}", name = vm(name)),
            CreateVm(spec) => t!("Create {name}", name = vm(&spec.name)),
            RenameVm { name, new_name, .. } => {
                if folders::leaf(name) == folders::leaf(new_name) {
                    let folder = folders::folder_of(new_name);
                    let target = if folder.is_empty() { t!("the top level") } else { &folder };
                    t!("Move {name} to {target}", name = vm(name), target = target)
                } else {
                    t!("Rename {name} to {new_name}", name = vm(name), new_name = vm(new_name))
                }
            }
            RenameMany { title, .. } => title.clone(),
            DeleteVm { name, .. } => t!("Delete {name}", name = vm(name)),
            ExportVm { name, .. } => t!("Export {name}", name = vm(name)),
            ImportVm { path, .. } => t!("Import {path}", path = file_name(path)),
            FetchImage { source, .. } => {
                let found = crate::fetch::source(source);
                let title = found.map_or(source.as_str(), |s| s.title);
                // Only what a signature vouches for is called verified.
                if found.is_some_and(|s| s.microsoft().is_some()) {
                    t!("Download {image} from Microsoft", image = title)
                } else {
                    t!("Download and verify {image}", image = title)
                }
            }
            CheckImage { path, .. } => t!("Check {file} against Microsoft's checksums", file = file_name(path)),
            RemoveSetupDisc { name, .. } => t!("Remove the setup disc of {name}", name = vm(name)),
            CaptureTemplate { template, .. } => t!("Save template {name}", name = template),
            DeleteTemplate { template, .. } => t!("Delete template {name}", name = template),
            CreateFromTemplate { spec, template, .. } => {
                t!("Create {name} from {template}", name = vm(&spec.name), template = template)
            }
            Checkpoint { name, .. } => t!("Checkpoint {name}", name = vm(name)),
            ApplyCheckpoint { checkpoint_name, .. } => t!("Apply checkpoint {checkpoint_name}", checkpoint_name = checkpoint_name),
            RenameCheckpoint { new_name, .. } => t!("Rename checkpoint to {new_name}", new_name = new_name),
            DeleteCheckpoint { checkpoint_name, include_children, .. } => {
                if *include_children {
                    t!("Delete checkpoint subtree {checkpoint_name}", checkpoint_name = checkpoint_name)
                } else {
                    t!("Delete checkpoint {checkpoint_name}", checkpoint_name = checkpoint_name)
                }
            }
            ExportCheckpoint { checkpoint_name, .. } => t!("Export checkpoint {checkpoint_name}", checkpoint_name = checkpoint_name),
            SetProcessor { .. } => t!("Apply processor settings").into(),
            SetMemory { .. } => t!("Apply memory settings").into(),
            SetGeneral { .. } => t!("Apply general settings").into(),
            SetSecureBoot { .. } => t!("Apply Secure Boot settings").into(),
            SetBootOrder { .. } => t!("Change boot order").into(),
            SetTpm { enabled, .. } => {
                if *enabled { t!("Enable virtual TPM") } else { t!("Disable virtual TPM") }.to_owned()
            }
            SetIntegrationService { service_name, enabled, .. } => {
                if *enabled { t!("Enable {service}", service = service_name) } else { t!("Disable {service}", service = service_name) }
            }
            AddDisk { path, .. } => t!("Attach {path}", path = file_name(path)),
            RemoveDisk { slot, .. } => t!("Detach disk at {slot}", slot = slot.label()),
            AddDvd { .. } => t!("Add DVD drive").into(),
            SetDvdMedia { path, .. } => {
                if path.is_empty() {
                    t!("Eject media").into()
                } else {
                    t!("Insert {path}", path = file_name(path))
                }
            }
            RemoveDvd { slot, .. } => t!("Remove DVD drive at {slot}", slot = slot.label()),
            AddScsiController { .. } => t!("Add SCSI controller").into(),
            AddNic { .. } => t!("Add network adapter").into(),
            RemoveNic { nic_name, .. } => t!("Remove {nic_name}", nic_name = nic_name),
            SetNic { nic_name, .. } => t!("Configure {nic_name}", nic_name = nic_name),
            CreateSwitch { name, .. } => t!("Create switch {name}", name = name),
            RemoveSwitch { name, .. } => t!("Remove switch {name}", name = name),
            RenameSwitch { name, new_name, .. } => t!("Rename switch {name} to {new_name}", name = name, new_name = new_name),
            SetSwitchNotes { name, .. } => t!("Change where switch {name} can be used", name = name),
            ResetSwitches { .. } => t!("Reset the virtual switches").to_owned(),
            CreateVhd { path, .. } => t!("Create {path}", path = file_name(path)),
            ResizeVhd { path, .. } => t!("Resize {path}", path = file_name(path)),
            ConvertVhd { path, .. } => t!("Convert {path}", path = file_name(path)),
            CompactVhd { path } => t!("Compact {path}", path = file_name(path)),
            MergeVhd { path } => t!("Merge {path}", path = file_name(path)),
            MountVhd { path, .. } => t!("Mount {path}", path = file_name(path)),
            DismountVhd { path } => t!("Dismount {path}", path = file_name(path)),
            SetHostSettings { .. } => t!("Apply Hyper-V settings").into(),
            RestartElevated => t!("Restart as administrator").into(),
            OpenPath { path } => t!("Open {path}", path = file_name(path)),
            SendToGuest { name, sources, .. } => {
                if sources.len() == 1 { t!("Send 1 item to {name}", name = vm(name)) } else { t!("Send {count} items to {name}", count = sources.len(), name = vm(name)) }
            }
            GuestUpload { sources, .. } => if sources.len() == 1 { t!("Upload 1 item").to_owned() } else { t!("Upload {count} items", count = sources.len()) },
            GuestDownload { sources, .. } => if sources.len() == 1 { t!("Download 1 item").to_owned() } else { t!("Download {count} items", count = sources.len()) },
            GuestDelete { paths, .. } => if paths.len() == 1 { t!("Delete 1 item in guest").to_owned() } else { t!("Delete {count} items in guest", count = paths.len()) },
            GuestMkdir { path, .. } => t!("Create folder {path}", path = file_name(path)),
            EnableGpu { name, .. } => t!("Enable GPU acceleration for {name}", name = vm(name)),
            UpdateGpuDrivers { name, .. } => t!("Update GPU drivers in {name}", name = vm(name)),
            DisableGpu { name, .. } => t!("Disable GPU acceleration for {name}", name = vm(name)),
        }
    }

    /// Quick, incidental actions that should not produce a success toast.
    pub fn is_quiet(&self) -> bool {
        matches!(
            self,
            Action::Connect { .. } | Action::OpenPath { .. } | Action::RestartElevated
        )
    }

    /// The flag that stops this action, for those that can be stopped.
    pub fn cancel_flag(&self) -> Option<&crate::fetch::CancelFlag> {
        match self {
            Action::FetchImage { cancel, .. } | Action::CheckImage { cancel, .. } => Some(cancel),
            _ => None,
        }
    }

    /// The VM this action targets, when there is exactly one.
    pub fn vm_id(&self) -> Option<&str> {
        use Action::*;
        match self {
            Start { id, .. } | TurnOff { id, .. } | ShutDown { id, .. } | Save { id, .. }
            | Pause { id, .. } | Resume { id, .. } | Reset { id, .. }
            | DeleteSavedState { id, .. } | Connect { id, .. } | RenameVm { id, .. }
            | DeleteVm { id, .. } | ExportVm { id, .. } | Checkpoint { id, .. }
            | ApplyCheckpoint { id, .. } | RenameCheckpoint { id, .. }
            | DeleteCheckpoint { id, .. } | ExportCheckpoint { id, .. }
            | SetProcessor { id, .. } | SetMemory { id, .. } | SetGeneral { id, .. }
            | SetSecureBoot { id, .. } | SetBootOrder { id, .. } | SetTpm { id, .. }
            | SetIntegrationService { id, .. } | AddDisk { id, .. } | RemoveDisk { id, .. }
            | AddDvd { id, .. } | SetDvdMedia { id, .. } | RemoveDvd { id, .. }
            | AddScsiController { id } | AddNic { id, .. } | RemoveNic { id, .. }
            | SetNic { id, .. } | SendToGuest { id, .. } | GuestUpload { id, .. }
            | GuestDownload { id, .. } | GuestDelete { id, .. } | GuestMkdir { id, .. }
            | EnableGpu { id, .. } | UpdateGpuDrivers { id, .. } | DisableGpu { id, .. }
            | RemoveSetupDisc { id, .. } | CaptureTemplate { id, .. } => Some(id),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_within_folder_vs_move() {
        let rename = Action::RenameVm {
            id: "1".into(),
            name: "Lab/Old".into(),
            new_name: "Lab/New".into(),
        };
        assert_eq!(rename.title(), "Rename Old to New");
        let mv = Action::RenameVm {
            id: "1".into(),
            name: "Lab/Vm".into(),
            new_name: "Prod/Web/Vm".into(),
        };
        assert_eq!(mv.title(), "Move Vm to Prod/Web");
        let to_root = Action::RenameVm {
            id: "1".into(),
            name: "Lab/Vm".into(),
            new_name: "Vm".into(),
        };
        assert_eq!(to_root.title(), "Move Vm to the top level");
    }

    #[test]
    fn titles_use_file_names_not_full_paths() {
        let a = Action::CompactVhd {
            path: r"C:\Hyper-V\Disks\data.vhdx".into(),
        };
        assert_eq!(a.title(), "Compact data.vhdx");
    }
}
