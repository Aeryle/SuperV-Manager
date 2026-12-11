//! The real backend: Hyper-V driven through the PowerShell session pool.

use super::ps_host::PsPool;
use super::{Action, Backend, Error, ProgressFn, Result};
use crate::console::{Console, Request, Waker};
use crate::model::*;
use base64::Engine as _;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

pub struct HyperVBackend {
    pool: PsPool,
}

impl HyperVBackend {
    pub fn new() -> Self {
        Self {
            pool: PsPool::new(3),
        }
    }

    fn query<T: DeserializeOwned>(&self, function: &str, args: Value) -> Result<T> {
        let value = self.pool.call(function, args, &mut |_| {})?;
        serde_json::from_value(value)
            .map_err(|e| Error::new(format!("Unexpected reply from {function}: {e}")))
    }
}

impl HyperVBackend {
    /// Creates a virtual machine with a second disc that answers the
    /// installer's questions. The disc is written here, so the password
    /// never travels through PowerShell.
    fn create_unattended(&self, spec: &NewVmSpec, progress: ProgressFn<'_>) -> Result<Value> {
        let Some(unattend) = &spec.unattend else {
            return Err(Error::new("Nothing to answer the installer with."));
        };
        progress(super::Progress {
            percent: Some(3),
            message: t!("Writing the setup disc").to_owned(),
        });
        let disc = crate::media::setup_disc(unattend, crate::util::now_unix()).map_err(Error::new)?;
        let mut tag = [0u8; 8];
        getrandom::fill(&mut tag).map_err(|e| Error::new(format!("No random numbers available: {e}")))?;
        let tag: String = tag.iter().map(|b| format!("{b:02x}")).collect();
        let staged = std::env::temp_dir().join(format!("superv-setup-{tag}.iso"));
        std::fs::write(&staged, disc)
            .map_err(|e| Error::new(format!("Could not write {}: {e}", staged.display())))?;

        let windows = unattend.os.is_windows();
        let mut args = json!(spec);
        if let Some(map) = args.as_object_mut() {
            map.remove("unattend");
            map.insert("setup_disc".into(), json!(staged));
            map.insert("setup_kind".into(), json!(if windows { "Windows" } else { "Ubuntu" }));
            // A Windows disc waits for a key before it starts.
            map.insert("press_key".into(), json!(windows && spec.start_after_creation));
        }
        let result = self.pool.call_isolated("Svm-CreateVm", args, progress);
        // Moved next to the virtual machine on success; never left behind.
        let _ = std::fs::remove_file(&staged);
        result
    }
}

/// Downloads and verifies an installation image. See [`crate::fetch`].
fn fetch_image(
    source: &str,
    language: &str,
    folder: &str,
    cancel: &crate::fetch::CancelFlag,
    progress: ProgressFn<'_>,
) -> Result<Value> {
    let source = crate::fetch::source(source)
        .ok_or_else(|| Error::new(format!("There is no image called {source}.")))?;
    let fetched = crate::fetch::fetch_image(
        &crate::fetch::Https::new(),
        source,
        language,
        std::path::Path::new(folder),
        cancel,
        &mut |step| {
            progress(super::Progress {
                percent: step.percent,
                message: step.message,
            })
        },
        crate::util::now_unix(),
    )
    .map_err(Error::new)?;
    use crate::fetch::Vouched;
    let (vouched, signer, fingerprint, host) = match &fetched.vouched {
        Vouched::Signature(signer) => ("signature", signer.name.as_str(), signer.fingerprint.as_str(), ""),
        Vouched::Microsoft { host } => ("microsoft", "", "", host.as_str()),
    };
    Ok(json!({
        "path": fetched.path,
        "file_name": fetched.file_name,
        "size": fetched.size,
        "sha256": fetched.sha256,
        "vouched": vouched,
        "signer": signer,
        "fingerprint": fingerprint,
        "host": host,
        "reused": fetched.reused,
    }))
}

/// Compares an image with the checksums Microsoft publishes. See
/// [`crate::fetch::check_windows_image`].
fn check_image(path: &str, cancel: &crate::fetch::CancelFlag, progress: ProgressFn<'_>) -> Result<Value> {
    let checked = crate::fetch::check_windows_image(
        &crate::fetch::Https::new(),
        std::path::Path::new(path),
        cancel,
        &mut |step: crate::fetch::Step| {
            progress(super::Progress {
                percent: step.percent,
                message: step.message,
            })
        },
    )
    .map_err(Error::new)?;
    let (product, edition) = checked.matched.clone().unwrap_or_default();
    Ok(json!({
        "file_name": checked.file_name,
        "size": checked.size,
        "sha256": checked.sha256,
        "matched": checked.matched.is_some(),
        "product": product,
        "edition": edition,
        "published": checked.published,
    }))
}

impl Default for HyperVBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct VmList {
    vms: Vec<VmSummary>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SwitchList {
    switches: Vec<VSwitch>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AdapterList {
    adapters: Vec<HostNetAdapter>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct GpuList {
    gpus: Vec<HostGpu>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawThumbnail {
    width: u32,
    height: u32,
    data: String,
    /// Why there is no picture, when there is none.
    error: String,
}

/// Converts Hyper-V's RGB565 thumbnail into RGBA.
pub fn rgb565_to_rgba(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() * 2);
    for px in data.chunks_exact(2) {
        let v = u16::from_le_bytes([px[0], px[1]]);
        let r = ((v >> 11) & 0x1f) as u8;
        let g = ((v >> 5) & 0x3f) as u8;
        let b = (v & 0x1f) as u8;
        out.extend_from_slice(&[
            (r << 3) | (r >> 2),
            (g << 2) | (g >> 4),
            (b << 3) | (b >> 2),
            255,
        ]);
    }
    out
}

impl Backend for HyperVBackend {
    fn host_info(&self) -> Result<HostInfo> {
        self.query("Svm-HostInfo", json!({}))
    }

    fn list_vms(&self) -> Result<Vec<VmSummary>> {
        Ok(self.query::<VmList>("Svm-ListVms", json!({}))?.vms)
    }

    fn vm_details(&self, id: &str) -> Result<VmDetails> {
        self.query("Svm-VmDetails", json!({ "id": id }))
    }

    fn switches(&self) -> Result<Vec<VSwitch>> {
        Ok(self.query::<SwitchList>("Svm-Switches", json!({}))?.switches)
    }

    fn net_adapters(&self) -> Result<Vec<HostNetAdapter>> {
        Ok(self
            .query::<AdapterList>("Svm-NetAdapters", json!({}))?
            .adapters)
    }

    fn vhd_info(&self, path: &str) -> Result<VhdInfo> {
        self.query("Svm-VhdInfo", json!({ "path": path }))
    }

    fn thumbnail(&self, id: &str, width: u32, height: u32) -> Result<Option<Thumbnail>> {
        let raw: RawThumbnail = self.query(
            "Svm-Thumbnail",
            json!({ "id": id, "width": width, "height": height }),
        )?;
        if !raw.error.is_empty() {
            return Err(Error::new(raw.error));
        }
        if raw.width == 0 || raw.height == 0 || raw.data.is_empty() {
            return Ok(None);
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(raw.data.as_bytes())
            .map_err(|e| Error::new(format!("Malformed thumbnail: {e}")))?;
        if bytes.len() != (raw.width * raw.height * 2) as usize {
            return Err(Error::new(format!(
                "The picture has {} bytes instead of the {} that {} x {} needs.",
                bytes.len(),
                raw.width * raw.height * 2,
                raw.width,
                raw.height
            )));
        }
        Ok(Some(Thumbnail {
            width: raw.width,
            height: raw.height,
            rgba: rgb565_to_rgba(&bytes),
        }))
    }

    fn host_gpus(&self) -> Result<Vec<HostGpu>> {
        Ok(self.query::<GpuList>("Svm-HostGpus", json!({}))?.gpus)
    }

    fn guest_list(&self, id: &str, cred: &GuestCredential, path: &str) -> Result<GuestListing> {
        self.query(
            "Svm-GuestList",
            json!({ "id": id, "cred": cred, "path": path }),
        )
    }

    fn execute(&self, action: &Action, progress: ProgressFn<'_>) -> Result<Value> {
        // The two things that happen in the application itself rather than
        // in PowerShell: downloads, and writing the disc with the answers
        // for an unattended installation.
        match action {
            Action::FetchImage { source, language, folder, cancel } => return fetch_image(source, language, folder, cancel, progress),
            Action::CheckImage { path, cancel } => return check_image(path, cancel, progress),
            Action::CreateVm(spec) if spec.unattend.is_some() => return self.create_unattended(spec, progress),
            _ => {}
        }
        let (function, args) = ps_call(action)?;
        if changes_hyperv(action) {
            self.pool.call_isolated(function, args, progress)
        } else {
            self.pool.call(function, args, progress)
        }
    }

    fn open_console(&self, id: &str, wake: Waker, request: Request) -> Console {
        #[cfg(windows)]
        {
            crate::console::rdp::open(id, wake, request)
        }
        #[cfg(not(windows))]
        {
            let _ = (id, wake, request);
            Console::failed("The console of a Hyper-V virtual machine is only available on Windows.")
        }
    }

    fn label(&self) -> &'static str {
        "Hyper-V"
    }
}

/// Whether an action changes Hyper-V itself, as opposed to working inside a
/// guest or on the desktop. Changes run apart from the pooled sessions (see
/// [`PsPool`]); the others stay on them, which keeps a guest's PowerShell
/// Direct connection open between file operations.
fn changes_hyperv(action: &Action) -> bool {
    use Action::*;
    !matches!(
        action,
        Connect { .. }
            | OpenPath { .. }
            | RestartElevated
            | FetchImage { .. }
            | CheckImage { .. }
            | GuestUpload { .. }
            | GuestDownload { .. }
            | GuestDelete { .. }
            | GuestMkdir { .. }
    )
}

/// Maps an action to the library function implementing it and its arguments.
fn ps_call(action: &Action) -> Result<(&'static str, Value)> {
    use Action::*;
    Ok(match action {
        Start { id, .. } => ("Svm-Start", json!({ "id": id })),
        TurnOff { id, .. } => ("Svm-TurnOff", json!({ "id": id })),
        ShutDown { id, .. } => ("Svm-ShutDown", json!({ "id": id })),
        Save { id, .. } => ("Svm-Save", json!({ "id": id })),
        Pause { id, .. } => ("Svm-Pause", json!({ "id": id })),
        Resume { id, .. } => ("Svm-Resume", json!({ "id": id })),
        Reset { id, .. } => ("Svm-Reset", json!({ "id": id })),
        DeleteSavedState { id, .. } => ("Svm-DeleteSavedState", json!({ "id": id })),
        Connect { id, .. } => ("Svm-Connect", json!({ "id": id })),

        CreateVm(spec) => ("Svm-CreateVm", json!(spec)),
        RenameVm { id, new_name, .. } => {
            ("Svm-RenameVm", json!({ "id": id, "new_name": new_name }))
        }
        RenameMany { renames, folder_move, .. } => (
            "Svm-RenameMany",
            json!({ "renames": renames, "folder_move": folder_move }),
        ),
        DeleteVm { id, delete_disks, .. } => {
            ("Svm-DeleteVm", json!({ "id": id, "delete_disks": delete_disks }))
        }
        ExportVm { id, path, .. } => ("Svm-ExportVm", json!({ "id": id, "path": path })),
        ImportVm { path, mode } => ("Svm-ImportVm", json!({ "path": path, "mode": mode })),
        FetchImage { .. } | CheckImage { .. } => return Err(Error::new("Downloads do not run in PowerShell.")),
        RemoveSetupDisc { id, .. } => ("Svm-RemoveSetupDisc", json!({ "id": id })),
        CaptureTemplate { id, path, replace, .. } => (
            "Svm-CaptureTemplate",
            json!({ "id": id, "path": path, "replace": replace }),
        ),
        DeleteTemplate { path, .. } => ("Svm-DeleteTemplate", json!({ "path": path })),
        CreateFromTemplate { template_path, spec, .. } => (
            "Svm-CreateFromTemplate",
            json!({
                "template_path": template_path,
                "name": spec.name,
                "base_path": spec.base_path,
                "processor_count": spec.processor_count,
                "memory_startup": spec.memory_startup,
                "dynamic_memory": spec.dynamic_memory,
                "switch_name": spec.switch_name,
                "start_after_creation": spec.start_after_creation,
            }),
        ),

        Checkpoint { id, checkpoint_name, .. } => (
            "Svm-Checkpoint",
            json!({ "id": id, "checkpoint_name": checkpoint_name }),
        ),
        ApplyCheckpoint { id, checkpoint_id, .. } => (
            "Svm-ApplyCheckpoint",
            json!({ "id": id, "checkpoint_id": checkpoint_id }),
        ),
        RenameCheckpoint { id, checkpoint_id, new_name } => (
            "Svm-RenameCheckpoint",
            json!({ "id": id, "checkpoint_id": checkpoint_id, "new_name": new_name }),
        ),
        DeleteCheckpoint { id, checkpoint_id, include_children, .. } => (
            "Svm-DeleteCheckpoint",
            json!({ "id": id, "checkpoint_id": checkpoint_id, "include_children": include_children }),
        ),
        ExportCheckpoint { id, checkpoint_id, path, .. } => (
            "Svm-ExportCheckpoint",
            json!({ "id": id, "checkpoint_id": checkpoint_id, "path": path }),
        ),

        SetProcessor { id, settings } => {
            ("Svm-SetProcessor", json!({ "id": id, "settings": settings }))
        }
        SetMemory { id, settings } => ("Svm-SetMemory", json!({ "id": id, "settings": settings })),
        SetGeneral { id, settings } => {
            ("Svm-SetGeneral", json!({ "id": id, "settings": settings }))
        }
        SetSecureBoot { id, enabled, template } => (
            "Svm-SetSecureBoot",
            json!({ "id": id, "enabled": enabled, "template": template }),
        ),
        SetBootOrder { id, order } => ("Svm-SetBootOrder", json!({ "id": id, "order": order })),
        SetTpm { id, enabled } => ("Svm-SetTpm", json!({ "id": id, "enabled": enabled })),
        SetIntegrationService { id, service_id, enabled, .. } => (
            "Svm-SetIntegrationService",
            json!({ "id": id, "service_id": service_id, "enabled": enabled }),
        ),

        AddDisk { id, path } => ("Svm-AddDisk", json!({ "id": id, "path": path })),
        RemoveDisk { id, slot } => ("Svm-RemoveDisk", json!({ "id": id, "slot": slot })),
        AddDvd { id, path } => ("Svm-AddDvd", json!({ "id": id, "path": path })),
        SetDvdMedia { id, slot, path } => (
            "Svm-SetDvdMedia",
            json!({ "id": id, "slot": slot, "path": path }),
        ),
        RemoveDvd { id, slot } => ("Svm-RemoveDvd", json!({ "id": id, "slot": slot })),
        AddScsiController { id } => ("Svm-AddScsiController", json!({ "id": id })),

        AddNic { id, switch_name } => {
            ("Svm-AddNic", json!({ "id": id, "switch_name": switch_name }))
        }
        RemoveNic { id, nic_id, .. } => ("Svm-RemoveNic", json!({ "id": id, "nic_id": nic_id })),
        SetNic { id, nic_id, config, .. } => (
            "Svm-SetNic",
            json!({ "id": id, "nic_id": nic_id, "config": config }),
        ),

        CreateSwitch { name, kind, net_adapter, allow_management_os, folder } => (
            "Svm-CreateSwitch",
            json!({
                "name": name,
                "kind": kind,
                "net_adapter": net_adapter,
                "allow_management_os": allow_management_os,
                "notes": notes_with_folder("", folder),
            }),
        ),
        SetSwitchNotes { id, notes, .. } => ("Svm-SetSwitchNotes", json!({ "id": id, "notes": notes })),
        ResetSwitches { remove, ensure, reconnect_to } => (
            "Svm-ResetSwitches",
            json!({
                "remove": remove.iter().map(|(id, _)| id).collect::<Vec<_>>(),
                "ensure": ensure,
                "reconnect_to": reconnect_to,
            }),
        ),
        RemoveSwitch { id, .. } => ("Svm-RemoveSwitch", json!({ "id": id })),
        RenameSwitch { id, new_name, .. } => {
            ("Svm-RenameSwitch", json!({ "id": id, "new_name": new_name }))
        }

        CreateVhd { path, size, kind, parent_path } => (
            "Svm-CreateVhd",
            json!({ "path": path, "size": size, "kind": kind, "parent_path": parent_path }),
        ),
        ResizeVhd { path, size } => ("Svm-ResizeVhd", json!({ "path": path, "size": size })),
        ConvertVhd { path, destination, kind } => (
            "Svm-ConvertVhd",
            json!({ "path": path, "destination": destination, "kind": kind }),
        ),
        CompactVhd { path } => ("Svm-CompactVhd", json!({ "path": path })),
        MergeVhd { path } => ("Svm-MergeVhd", json!({ "path": path })),
        MountVhd { path, read_only } => {
            ("Svm-MountVhd", json!({ "path": path, "read_only": read_only }))
        }
        DismountVhd { path } => ("Svm-DismountVhd", json!({ "path": path })),

        SetHostSettings { default_vm_path, default_vhd_path, enhanced_session_mode } => (
            "Svm-SetHostSettings",
            json!({ "default_vm_path": default_vm_path, "default_vhd_path": default_vhd_path, "enhanced_session_mode": enhanced_session_mode }),
        ),
        RestartElevated => {
            let exe = std::env::current_exe()
                .map_err(|e| Error::new(format!("Cannot locate the application: {e}")))?;
            if !cfg!(windows) {
                return Err(Error::new(
                    "Restarting elevated is only possible when running on Windows.",
                ));
            }
            ("Svm-RestartElevated", json!({ "exe": exe }))
        }
        OpenPath { path } => ("Svm-OpenPath", json!({ "path": path })),

        SendToGuest { id, sources, destination, .. } => (
            "Svm-SendToGuest",
            json!({ "id": id, "sources": sources, "destination": destination }),
        ),
        GuestUpload { id, cred, sources, destination } => (
            "Svm-GuestUpload",
            json!({ "id": id, "cred": cred, "sources": sources, "destination": destination }),
        ),
        GuestDownload { id, cred, sources, destination } => (
            "Svm-GuestDownload",
            json!({ "id": id, "cred": cred, "sources": sources, "destination": destination }),
        ),
        GuestDelete { id, cred, paths } => (
            "Svm-GuestDelete",
            json!({ "id": id, "cred": cred, "paths": paths }),
        ),
        GuestMkdir { id, cred, path } => (
            "Svm-GuestMkdir",
            json!({ "id": id, "cred": cred, "path": path }),
        ),

        EnableGpu { id, setup, .. } => ("Svm-EnableGpu", json!({ "id": id, "setup": setup })),
        UpdateGpuDrivers { id, pnp_device_id, .. } => (
            "Svm-UpdateGpuDrivers",
            json!({ "id": id, "pnp_device_id": pnp_device_id }),
        ),
        DisableGpu { id, .. } => ("Svm-DisableGpu", json!({ "id": id })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb565_expands_to_full_range() {
        // white, black, pure red, pure green, pure blue
        let data = [0xff, 0xff, 0x00, 0x00, 0x00, 0xf8, 0xe0, 0x07, 0x1f, 0x00];
        let rgba = rgb565_to_rgba(&data);
        assert_eq!(&rgba[0..4], &[255, 255, 255, 255]);
        assert_eq!(&rgba[4..8], &[0, 0, 0, 255]);
        assert_eq!(&rgba[8..12], &[255, 0, 0, 255]);
        assert_eq!(&rgba[12..16], &[0, 255, 0, 255]);
        assert_eq!(&rgba[16..20], &[0, 0, 255, 255]);
    }

    #[test]
    fn only_guest_and_desktop_actions_share_pooled_sessions() {
        let s = String::new;
        let cred = GuestCredential::default();
        assert!(changes_hyperv(&Action::Start { id: s(), name: s() }));
        assert!(changes_hyperv(&Action::AddDvd { id: s(), path: s() }));
        assert!(changes_hyperv(&Action::Checkpoint { id: s(), name: s(), checkpoint_name: s() }));
        assert!(changes_hyperv(&Action::MountVhd { path: s(), read_only: true }));
        // Sending files switches the Guest Service Interface on.
        assert!(changes_hyperv(&Action::SendToGuest { id: s(), name: s(), sources: vec![], destination: s() }));
        assert!(!changes_hyperv(&Action::GuestMkdir { id: s(), cred: cred.clone(), path: s() }));
        assert!(!changes_hyperv(&Action::GuestDelete { id: s(), cred, paths: vec![] }));
        assert!(!changes_hyperv(&Action::Connect { id: s(), name: s() }));
        assert!(!changes_hyperv(&Action::OpenPath { path: s() }));
    }

    #[test]
    fn every_action_maps_to_a_library_function() {
        let library = include_str!("scripts/svm.ps1");
        let cred = GuestCredential::default();
        let slot = DriveSlot::default();
        let s = String::new;
        let actions = vec![
            Action::Start { id: s(), name: s() },
            Action::TurnOff { id: s(), name: s() },
            Action::ShutDown { id: s(), name: s() },
            Action::Save { id: s(), name: s() },
            Action::Pause { id: s(), name: s() },
            Action::Resume { id: s(), name: s() },
            Action::Reset { id: s(), name: s() },
            Action::DeleteSavedState { id: s(), name: s() },
            Action::Connect { id: s(), name: s() },
            Action::RenameVm { id: s(), name: s(), new_name: s() },
            Action::RenameMany { title: s(), renames: vec![], folder_move: Some((s(), s())) },
            Action::RemoveSetupDisc { id: s(), name: s() },
            Action::CaptureTemplate { id: s(), name: s(), template: s(), path: s(), replace: false },
            Action::DeleteTemplate { template: s(), path: s() },
            Action::CreateFromTemplate { template: s(), template_path: s(), spec: NewVmSpec::default() },
            Action::SetSwitchNotes { id: s(), name: s(), notes: s() },
            Action::ResetSwitches { remove: vec![], ensure: vec![(s(), SwitchKind::Private)], reconnect_to: s() },
            Action::DeleteVm { id: s(), name: s(), delete_disks: false },
            Action::ExportVm { id: s(), name: s(), path: s() },
            Action::ImportVm { path: s(), mode: ImportMode::Copy },
            Action::Checkpoint { id: s(), name: s(), checkpoint_name: s() },
            Action::ApplyCheckpoint { id: s(), checkpoint_id: s(), checkpoint_name: s() },
            Action::RenameCheckpoint { id: s(), checkpoint_id: s(), new_name: s() },
            Action::DeleteCheckpoint { id: s(), checkpoint_id: s(), checkpoint_name: s(), include_children: true },
            Action::ExportCheckpoint { id: s(), checkpoint_id: s(), checkpoint_name: s(), path: s() },
            Action::SetProcessor { id: s(), settings: Default::default() },
            Action::SetMemory { id: s(), settings: Default::default() },
            Action::SetGeneral { id: s(), settings: Default::default() },
            Action::SetSecureBoot { id: s(), enabled: true, template: s() },
            Action::SetBootOrder { id: s(), order: vec![] },
            Action::SetTpm { id: s(), enabled: true },
            Action::SetIntegrationService { id: s(), service_id: s(), service_name: s(), enabled: true },
            Action::AddDisk { id: s(), path: s() },
            Action::RemoveDisk { id: s(), slot: slot.clone() },
            Action::AddDvd { id: s(), path: s() },
            Action::SetDvdMedia { id: s(), slot: slot.clone(), path: s() },
            Action::RemoveDvd { id: s(), slot },
            Action::AddScsiController { id: s() },
            Action::AddNic { id: s(), switch_name: s() },
            Action::RemoveNic { id: s(), nic_id: s(), nic_name: s() },
            Action::SetNic { id: s(), nic_id: s(), nic_name: s(), config: Default::default() },
            Action::CreateSwitch { name: s(), kind: SwitchKind::Internal, net_adapter: s(), allow_management_os: true, folder: s() },
            Action::RemoveSwitch { id: s(), name: s() },
            Action::RenameSwitch { id: s(), name: s(), new_name: s() },
            Action::CreateVhd { path: s(), size: 0, kind: VhdKind::Dynamic, parent_path: s() },
            Action::ResizeVhd { path: s(), size: 0 },
            Action::ConvertVhd { path: s(), destination: s(), kind: VhdKind::Fixed },
            Action::CompactVhd { path: s() },
            Action::MergeVhd { path: s() },
            Action::MountVhd { path: s(), read_only: true },
            Action::DismountVhd { path: s() },
            Action::SetHostSettings { default_vm_path: s(), default_vhd_path: s(), enhanced_session_mode: true },
            Action::OpenPath { path: s() },
            Action::SendToGuest { id: s(), name: s(), sources: vec![], destination: s() },
            Action::GuestUpload { id: s(), cred: cred.clone(), sources: vec![], destination: s() },
            Action::GuestDownload { id: s(), cred: cred.clone(), sources: vec![], destination: s() },
            Action::GuestDelete { id: s(), cred: cred.clone(), paths: vec![] },
            Action::GuestMkdir { id: s(), cred, path: s() },
            Action::EnableGpu {
                id: s(),
                name: s(),
                setup: GpuSetup { instance_path: s(), pnp_device_id: s(), resource_percent: 50, install_drivers: true },
            },
            Action::UpdateGpuDrivers { id: s(), name: s(), pnp_device_id: s() },
            Action::DisableGpu { id: s(), name: s() },
        ];
        for action in actions {
            let (function, _) = ps_call(&action).unwrap();
            assert!(
                library.contains(&format!("function {function} ")),
                "{function} is missing from svm.ps1"
            );
        }
        for function in [
            "Svm-HostInfo", "Svm-ListVms", "Svm-VmDetails", "Svm-Switches", "Svm-NetAdapters",
            "Svm-VhdInfo", "Svm-Thumbnail", "Svm-HostGpus", "Svm-GuestList", "Svm-CreateVm",
            "Svm-RestartElevated",
        ] {
            assert!(
                library.contains(&format!("function {function} ")),
                "{function} is missing from svm.ps1"
            );
        }
    }

    #[test]
    fn downloads_and_passwords_never_go_through_powershell() {
        let fetch = Action::FetchImage { source: "debian".into(), language: String::new(), folder: String::new(), cancel: Default::default() };
        assert!(ps_call(&fetch).is_err());
        let check = Action::CheckImage { path: r"C:\ISO\Win11.iso".into(), cancel: Default::default() };
        assert!(ps_call(&check).is_err());
        assert!(!changes_hyperv(&fetch) && !changes_hyperv(&check));
        // The password of an unattended setup is not part of what is sent.
        let spec = NewVmSpec {
            unattend: Some(Unattend {
                os: UnattendOs::WindowsPro,
                user: "sam".into(),
                password: "hunter2-secret".into(),
                computer_name: "PC".into(),
                media_language: String::new(),
                locale: String::new(),
                time_zone: String::new(),
            }),
            ..NewVmSpec::default()
        };
        let (_, args) = ps_call(&Action::CreateVm(spec.clone())).unwrap();
        assert!(!args.to_string().contains("hunter2"), "{args}");
        assert!(!format!("{spec:?}").contains("hunter2"));
        assert!(!format!("{:?}", Action::CreateVm(spec)).contains("hunter2"));
    }

    #[test]
    fn folder_switches_are_marked_in_their_notes() {
        let action = Action::CreateSwitch {
            name: "Lab LAN".into(),
            kind: SwitchKind::Private,
            net_adapter: String::new(),
            allow_management_os: false,
            folder: " Lab / Web ".into(),
        };
        let (_, args) = ps_call(&action).unwrap();
        assert_eq!(args["notes"], "[Super-V folder: Lab/Web]");
        let switch = VSwitch { notes: "Mine\r\n[Super-V folder: Lab/Web]".into(), ..Default::default() };
        assert_eq!(switch.folder(), "Lab/Web");
        assert_eq!(switch.user_notes(), "Mine");
        assert!(switch.usable_in("Lab/Web") && switch.usable_in("Lab/Web/Deep"));
        assert!(!switch.usable_in("Lab") && !switch.usable_in("") && !switch.usable_in("Lab/Webby"));
        // A switch without the line is for everyone.
        let open = VSwitch { notes: "Just notes".into(), ..Default::default() };
        assert!(open.folder().is_empty() && open.usable_in("") && open.usable_in("Anywhere/At/All"));
        assert_eq!(notes_with_folder("Mine\r\n[Super-V folder: Old]", "New"), "Mine\r\n[Super-V folder: New]");
        assert_eq!(notes_with_folder("[Super-V folder: Old]", ""), "");
    }

    #[test]
    fn create_vm_arguments_have_the_shape_the_script_expects() {
        let spec = NewVmSpec {
            name: "Lab/Web".into(),
            generation: 2,
            processor_count: 4,
            memory_startup: 4 << 30,
            dynamic_memory: true,
            switch_name: "Default Switch".into(),
            base_path: String::new(),
            disk: NewDisk::Create { size: 64 << 30 },
            iso_path: String::new(),
            secure_boot: true,
            secure_boot_template: "MicrosoftWindows".into(),
            tpm: true,
            nested_virtualization: false,
            automatic_checkpoints: false,
            start_after_creation: false,
            unattend: None,
        };
        let (_, args) = ps_call(&Action::CreateVm(spec)).unwrap();
        assert_eq!(args["disk"]["Create"]["size"], 64u64 << 30);
        assert_eq!(args["name"], "Lab/Web");
        let existing = serde_json::to_value(NewDisk::Existing { path: "x".into() }).unwrap();
        assert_eq!(existing["Existing"]["path"], "x");
        assert_eq!(serde_json::to_value(NewDisk::None).unwrap(), "None");
        assert_eq!(serde_json::to_value(ImportMode::Restore).unwrap(), "Restore");
        assert_eq!(serde_json::to_value(SwitchKind::External).unwrap(), "External");
        assert_eq!(serde_json::to_value(VhdKind::Differencing).unwrap(), "Differencing");
    }
}
