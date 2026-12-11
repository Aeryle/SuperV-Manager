//! Modal dialogs.

mod forms;
mod new_vm;
mod switches;
mod templates;

use super::theme::Palette;
use super::{App, Cmd, PickKind, PickTarget, Selection, widgets};
use crate::backend::Action;
use crate::folders;
use crate::model::*;
use eframe::egui::{self, Align, Layout, RichText, Ui};
use egui_phosphor::regular as icons;
pub use forms::{DiskForm, GpuForm, HostSettingsForm, ImportForm};
pub use new_vm::{EasyOs, NewVmDialog, NewVmMode, SERVER_VERSIONS, network_combo};
pub use switches::{ResetSwitchesForm, SwitchesForm, display_name as switch_display_name, purpose as switch_purpose};
pub use templates::{SaveTemplateForm, TemplatesForm};

/// What a single-line text prompt is for.
#[derive(Clone, Debug)]
pub enum InputKind {
    RenameVm { id: String, name: String },
    MoveVm { id: String, name: String },
    NewFolder { parent: String },
    RenameFolder { path: String },
    RenameCheckpoint { id: String, checkpoint_id: String },
}

pub struct InputForm {
    pub kind: InputKind,
    pub title: String,
    pub label: String,
    pub hint: String,
    pub value: String,
    pub confirm: &'static str,
    focused: bool,
}

/// What a destination-folder prompt is for.
#[derive(Clone, Debug)]
pub enum PathKind {
    ExportVm { id: String, name: String },
    ExportCheckpoint { id: String, checkpoint_id: String, checkpoint_name: String },
}

pub enum Dialog {
    NewVm(Box<NewVmDialog>),
    Import(ImportForm),
    Switches(SwitchesForm),
    ResetSwitches(ResetSwitchesForm),
    Templates(TemplatesForm),
    SaveTemplate(SaveTemplateForm),
    Disks(DiskForm),
    HostSettings(HostSettingsForm),
    Gpu(GpuForm),
    Input(InputForm),
    Path { kind: PathKind, title: String, value: String },
    DeleteVm { id: String, name: String, delete_disks: bool },
    RemoveFolder { path: String, count: usize },
    Confirm { title: String, message: String, confirm: String, danger: bool, action: Action },
    About,
}

/// Whether a dialog stays open after this frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Keep,
    Close,
}

impl Dialog {
    /// Opens on the easy setup, or on the form with every option in
    /// advanced mode.
    pub fn new_vm(folder: &str, host: Option<&HostInfo>, advanced: bool) -> Self {
        Self::NewVm(Box::new(NewVmDialog::new(folder, host, advanced)))
    }

    pub fn new_vm_from_template(folder: &str, host: Option<&HostInfo>, template: &str) -> Self {
        Self::NewVm(Box::new(NewVmDialog::from_template(folder, host, template)))
    }

    pub fn templates() -> Self {
        Self::Templates(TemplatesForm::default())
    }

    /// Opens the switches ready to create one that belongs to `folder`.
    pub fn switches_for_folder(folder: &str) -> Self {
        Self::Switches(SwitchesForm::for_folder(folder))
    }

    pub fn import() -> Self {
        Self::Import(ImportForm::default())
    }

    pub fn switches() -> Self {
        Self::Switches(SwitchesForm::default())
    }

    /// Opens the disk tools on an existing disk (or empty-handed).
    pub fn disks(path: &str) -> Self {
        Self::Disks(DiskForm::edit(path))
    }

    /// Opens the disk tools ready to create a disk, optionally attaching it
    /// to a VM (`(id, display name)`) afterwards.
    pub fn new_disk(path: &str, attach: Option<(String, String)>) -> Self {
        Self::Disks(DiskForm::create(path, attach))
    }

    pub fn host_settings(host: Option<&HostInfo>) -> Self {
        Self::HostSettings(HostSettingsForm::new(host))
    }

    pub fn gpu(vm: &VmSummary, current: Option<&GpuAdapter>) -> Self {
        Self::Gpu(GpuForm::new(vm, current))
    }

    pub fn confirm(title: &str, message: String, confirm: &str, danger: bool, action: Action) -> Self {
        Self::Confirm {
            title: title.to_owned(),
            message,
            confirm: confirm.to_owned(),
            danger,
            action,
        }
    }

    fn input(kind: InputKind, title: &str, label: &str, hint: &str, value: String, confirm: &'static str) -> Self {
        Self::Input(InputForm {
            kind,
            title: title.to_owned(),
            label: label.to_owned(),
            hint: hint.to_owned(),
            value,
            confirm,
            focused: false,
        })
    }

    pub fn rename_vm(vm: &VmSummary) -> Self {
        Self::input(
            InputKind::RenameVm { id: vm.id.clone(), name: vm.name.clone() },
            t!("Rename virtual machine"),
            t!("Name"),
            "",
            folders::leaf(&vm.name),
            t!("Rename"),
        )
    }

    pub fn move_vm(vm: &VmSummary) -> Self {
        Self::input(
            InputKind::MoveVm { id: vm.id.clone(), name: vm.name.clone() },
            t!("Move to folder"),
            t!("Folder"),
            t!("Leave empty for the top level. Use / for sub-folders, for example Lab/Web."),
            folders::folder_of(&vm.name),
            t!("Move"),
        )
    }

    pub fn new_folder(parent: &str) -> Self {
        Self::input(
            InputKind::NewFolder { parent: parent.to_owned() },
            t!("New folder"),
            t!("Folder name"),
            t!("Folders group virtual machines by name: a VM in folder Lab is called Lab/<name> in Hyper-V."),
            String::new(),
            t!("Create"),
        )
    }

    pub fn rename_folder(path: &str) -> Self {
        Self::input(
            InputKind::RenameFolder { path: path.to_owned() },
            t!("Rename or move folder"),
            t!("Folder path"),
            t!("Every virtual machine inside is renamed to match. Use / to nest it under another folder."),
            path.to_owned(),
            t!("Apply"),
        )
    }

    pub fn remove_folder(path: &str, count: usize) -> Self {
        Self::RemoveFolder { path: path.to_owned(), count }
    }

    pub fn rename_checkpoint(id: &str, checkpoint: &Checkpoint) -> Self {
        Self::input(
            InputKind::RenameCheckpoint { id: id.to_owned(), checkpoint_id: checkpoint.id.clone() },
            t!("Rename checkpoint"),
            t!("Name"),
            "",
            checkpoint.name.clone(),
            t!("Rename"),
        )
    }

    pub fn export_vm(vm: &VmSummary) -> Self {
        Self::Path {
            kind: PathKind::ExportVm { id: vm.id.clone(), name: vm.name.clone() },
            title: t!("Export {name}", name = folders::leaf(&vm.name)),
            value: String::new(),
        }
    }

    pub fn export_checkpoint(id: &str, checkpoint: &Checkpoint) -> Self {
        Self::Path {
            kind: PathKind::ExportCheckpoint {
                id: id.to_owned(),
                checkpoint_id: checkpoint.id.clone(),
                checkpoint_name: checkpoint.name.clone(),
            },
            title: t!("Export checkpoint {name}", name = checkpoint.name),
            value: String::new(),
        }
    }

    pub fn delete_vm(vm: &VmSummary) -> Self {
        Self::DeleteVm { id: vm.id.clone(), name: vm.name.clone(), delete_disks: false }
    }

    /// Delivers the result of a native file dialog to the field it was for.
    pub fn picked(&mut self, target: &PickTarget, path: &str) {
        match (self, target) {
            (Self::NewVm(f), PickTarget::NewVmIso) => f.set_iso(path),
            (Self::NewVm(f), PickTarget::NewVmDisk) => f.custom.disk_path = path.to_owned(),
            (Self::NewVm(f), PickTarget::NewVmLocation) => f.custom.location = path.to_owned(),
            (Self::SaveTemplate(f), PickTarget::TemplateFolder) => f.folder = path.to_owned(),
            (Self::Import(f), PickTarget::ImportPath) => f.path = path.to_owned(),
            (Self::Path { value, .. }, PickTarget::ExportDestination | PickTarget::CheckpointExportDestination) => {
                *value = path.to_owned();
            }
            (Self::Disks(f), PickTarget::DiskOpen) => f.set_path(path),
            (Self::Disks(f), PickTarget::DiskNewPath) => f.new_path = with_extension(path, "vhdx"),
            (Self::Disks(f), PickTarget::DiskParent) => f.parent_path = path.to_owned(),
            (Self::Disks(f), PickTarget::DiskConvertDestination) => f.convert_destination = with_extension(path, "vhdx"),
            (Self::HostSettings(f), PickTarget::HostVmPath) => f.vm_path = path.to_owned(),
            (Self::HostSettings(f), PickTarget::HostVhdPath) => f.vhd_path = path.to_owned(),
            _ => {}
        }
    }
}

/// Adds `.extension` when the user typed a bare file name.
fn with_extension(path: &str, extension: &str) -> String {
    let name = crate::util::file_name(path);
    if name.contains('.') { path.to_owned() } else { format!("{path}.{extension}") }
}

/// Shows a modal window with a title bar. `strict` dialogs hold form data,
/// so a stray click on the backdrop does not dismiss them.
pub(super) fn modal(
    ctx: &egui::Context,
    p: &Palette,
    id: &str,
    icon: &str,
    title: &str,
    width: f32,
    strict: bool,
    add: impl FnOnce(&mut Ui) -> Outcome,
) -> Outcome {
    let mut outcome = Outcome::Keep;
    let frame = egui::Frame::popup(&ctx.global_style())
        .fill(p.panel)
        .stroke(egui::Stroke::new(1.0, p.stroke))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::same(18));
    let response = egui::Modal::new(egui::Id::unique(("dialog", id))).frame(frame).show(ctx, |ui| {
        ui.set_width(width);
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon).size(20.0).color(p.accent));
            ui.label(RichText::new(title).size(17.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::icon_button(ui, icons::X, t!("Close")).clicked() {
                    outcome = Outcome::Close;
                }
            });
        });
        ui.add_space(6.0);
        if add(ui) == Outcome::Close {
            outcome = Outcome::Close;
        }
    });
    if response.should_close() && !(strict && response.backdrop_response.clicked()) {
        outcome = Outcome::Close;
    }
    outcome
}

/// A row of buttons that starts at the right edge and is one row tall.
/// A right-to-left layout on its own centres what is in it in all the height
/// that is left, which makes a dialog taller than its content, and on a
/// small screen taller than the window.
pub(super) fn button_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), add).inner
}

/// Right-aligned Cancel / confirm buttons. Returns `(confirm, cancel)`.
pub(super) fn footer(ui: &mut Ui, p: &Palette, confirm: &str, enabled: bool, danger: bool) -> (bool, bool) {
    let mut out = (false, false);
    ui.add_space(10.0);
    button_row(ui, |ui| {
        let button = if danger { widgets::danger(p, confirm) } else { widgets::primary(p, confirm) };
        out.0 = ui.add_enabled(enabled, button).clicked();
        out.1 = ui.button(t!("Cancel")).clicked();
    });
    out
}

impl App {
    pub(super) fn dialogs_ui(&mut self) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let outcome = self.show_dialog(&mut dialog);
        // A dialog may have opened its successor while being shown.
        if outcome == Outcome::Keep && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
    }

    fn show_dialog(&mut self, dialog: &mut Dialog) -> Outcome {
        let p = self.palette;
        let ctx = self.ctx.clone();
        match dialog {
            Dialog::NewVm(form) => form.show(self),
            Dialog::Import(form) => form.show(self),
            Dialog::Switches(form) => form.show(self),
            Dialog::ResetSwitches(form) => form.show(self),
            Dialog::Templates(form) => form.show(self),
            Dialog::SaveTemplate(form) => form.show(self),
            Dialog::Disks(form) => form.show(self),
            Dialog::HostSettings(form) => form.show(self),
            Dialog::Gpu(form) => form.show(self),
            Dialog::Input(form) => self.input_dialog(form),
            Dialog::Path { kind, title, value } => modal(&ctx, &p, "path", icons::EXPORT, title, 520.0, true, |ui| {
                ui.label(t!("Destination folder"));
                if widgets::path_field(ui, value, "C:\\Exports", 440.0) {
                    let target = match kind {
                        PathKind::ExportVm { .. } => PickTarget::ExportDestination,
                        PathKind::ExportCheckpoint { .. } => PickTarget::CheckpointExportDestination,
                    };
                    self.cmds.push(Cmd::Pick(target, PickKind::Folder));
                }
                widgets::hint(ui, &p, t!("A sub-folder named after the virtual machine is created there. Exports include the configuration, disks and checkpoints, and can take a while."));
                let (confirm, cancel) = footer(ui, &p, t!("Export"), !value.trim().is_empty(), false);
                if confirm {
                    let path = value.trim().to_owned();
                    let action = match kind.clone() {
                        PathKind::ExportVm { id, name } => Action::ExportVm { id, name, path },
                        PathKind::ExportCheckpoint { id, checkpoint_id, checkpoint_name } => {
                            Action::ExportCheckpoint { id, checkpoint_id, checkpoint_name, path }
                        }
                    };
                    self.cmds.push(Cmd::Run(action));
                }
                if confirm || cancel { Outcome::Close } else { Outcome::Keep }
            }),
            Dialog::DeleteVm { id, name, delete_disks } => {
                let leaf = folders::leaf(name);
                modal(&ctx, &p, "delete", icons::TRASH, &t!("Delete {leaf}", leaf = leaf), 480.0, false, |ui| {
                    ui.add(egui::Label::new(t!("This removes the virtual machine \"{leaf}\" and its checkpoints from Hyper-V. This cannot be undone.", leaf = leaf)).wrap());
                    ui.add_space(4.0);
                    ui.checkbox(delete_disks, t!("Also delete its virtual hard disk files"));
                    if *delete_disks {
                        widgets::warning(ui, &p, t!("The disks attached to this virtual machine will be permanently deleted. Parent disks shared with other virtual machines are kept."));
                    } else {
                        widgets::hint(ui, &p, t!("The virtual hard disks stay on this computer and can be attached to another virtual machine."));
                    }
                    let (confirm, cancel) = footer(ui, &p, t!("Delete"), true, true);
                    if confirm {
                        self.cmds.push(Cmd::Run(Action::DeleteVm { id: id.clone(), name: name.clone(), delete_disks: *delete_disks }));
                    }
                    if confirm || cancel { Outcome::Close } else { Outcome::Keep }
                })
            }
            Dialog::RemoveFolder { path, count } => {
                let title = if *count == 0 { t!("Remove folder") } else { t!("Ungroup folder") };
                modal(&ctx, &p, "remove-folder", icons::FOLDER_MINUS, title, 460.0, false, |ui| {
                    let parent = folders::parent(path);
                    let target = if parent.is_empty() { t!("the top level").to_owned() } else { format!("\"{parent}\"") };
                    let message = if *count == 0 {
                        t!("Remove the empty folder \"{path}\"?", path = path)
                    } else {
                        t!("Move the {count} virtual machine(s) in \"{path}\" up to {target} and remove the folder? Nothing is deleted; the virtual machines are renamed.", count = count, path = path, target = target)
                    };
                    ui.add(egui::Label::new(message).wrap());
                    let (confirm, cancel) = footer(ui, &p, if *count == 0 { t!("Remove") } else { t!("Ungroup") }, true, false);
                    if confirm {
                        self.rebase_folder(path, &parent, t!("Ungroup {path}", path = folders::folder_leaf(path)), false);
                    }
                    if confirm || cancel { Outcome::Close } else { Outcome::Keep }
                })
            }
            Dialog::Confirm { title, message, confirm, danger, action } => {
                let icon = if *danger { icons::WARNING } else { icons::QUESTION };
                modal(&ctx, &p, "confirm", icon, title, 460.0, false, |ui| {
                    ui.add(egui::Label::new(message.as_str()).wrap());
                    let (ok, cancel) = footer(ui, &p, confirm, true, *danger);
                    if ok {
                        self.cmds.push(Cmd::Run(action.clone()));
                    }
                    if ok || cancel { Outcome::Close } else { Outcome::Keep }
                })
            }
            Dialog::About => modal(&ctx, &p, "about", icons::CUBE_FOCUS, "Super-V Manager", 440.0, false, |ui| {
                ui.label(RichText::new(t!("Version {version}", version = env!("CARGO_PKG_VERSION"))).color(p.text_dim));
                ui.add_space(4.0);
                ui.add(egui::Label::new(t!("A modern manager for Hyper-V virtual machines: folders, file transfer, virtual disk tools and one-click GPU acceleration.")).wrap());
                ui.add_space(6.0);
                if let Some(host) = &self.host {
                    egui::Grid::new("about").num_columns(2).spacing([20.0, 5.0]).show(ui, |ui| {
                        widgets::kv(ui, &p, t!("Computer"), &host.computer_name);
                        widgets::kv(ui, &p, "Windows", t!("{os_caption} (build {os_build})", os_caption = host.os_caption, os_build = host.os_build));
                        widgets::kv(ui, &p, t!("Backend"), self.backend.label());
                        widgets::kv(ui, &p, t!("Privileges"), if host.is_admin { t!("Administrator") } else if host.is_hyperv_admin { t!("Hyper-V Administrator") } else { t!("Standard user") });
                    });
                }
                let mut outcome = Outcome::Keep;
                ui.add_space(8.0);
                button_row(ui, |ui| {
                    if ui.button(t!("Close")).clicked() {
                        outcome = Outcome::Close;
                    }
                });
                outcome
            }),
        }
    }

    /// Renames every VM inside `from` so that it lives under `to`, and keeps
    /// locally remembered (empty) folders in step.
    fn rebase_folder(&mut self, from: &str, to: &str, title: String, keep_destination: bool) {
        let renames: Vec<(String, String)> = self
            .vms
            .iter()
            .filter_map(|vm| folders::rebase(&vm.name, from, to).map(|new_name| (vm.id.clone(), new_name)))
            .collect();
        let extra = &mut self.settings.extra_folders;
        let mut updated: Vec<String> = Vec::new();
        for folder in extra.drain(..) {
            if folder == from {
                continue; // The folder itself goes away (or is re-added below).
            }
            if folders::is_within(&folder, from) {
                let rest = folder[from.len()..].trim_start_matches('/');
                updated.push(folders::normalize(&format!("{to}/{rest}")));
            } else {
                updated.push(folder);
            }
        }
        if keep_destination && !to.is_empty() {
            updated.push(to.to_owned());
        }
        updated.sort();
        updated.dedup();
        *extra = updated;
        self.save_settings();
        // Switches that belong to the folder follow it, even if it is empty.
        let has_switches = self.switches.iter().any(|switch| {
            let folder = switch.folder();
            !folder.is_empty() && folders::is_within(&folder, from)
        });
        if !renames.is_empty() || has_switches {
            let folder_move = Some((from.to_owned(), to.to_owned()));
            self.cmds.push(Cmd::Run(Action::RenameMany { title, renames, folder_move }));
        }
        self.cmds.push(Cmd::Select(Selection::Folder(to.to_owned())));
    }

    fn input_dialog(&mut self, form: &mut InputForm) -> Outcome {
        let p = self.palette;
        let ctx = self.ctx.clone();
        let existing_folders = self.folder_tree().all_paths();
        let title = form.title.clone();
        modal(&ctx, &p, "input", icons::PENCIL_SIMPLE, &title, 460.0, true, |ui| {
            ui.label(&form.label);
            let edit = ui.add(egui::TextEdit::singleline(&mut form.value).desired_width(f32::INFINITY));
            if !form.focused {
                edit.request_focus();
                form.focused = true;
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if !form.hint.is_empty() {
                widgets::hint(ui, &p, &form.hint);
            }

            // Moving offers the existing folders as shortcuts.
            if let InputKind::MoveVm { .. } = form.kind
                && !existing_folders.is_empty()
            {
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui.selectable_label(form.value.trim().is_empty(), t!("{icon}  Top level", icon = icons::HOUSE)).clicked() {
                            form.value.clear();
                        }
                        for folder in &existing_folders {
                            let selected = folders::normalize(&form.value) == *folder;
                            if ui.selectable_label(selected, format!("{}  {folder}", icons::FOLDER)).clicked() {
                                form.value = folder.clone();
                            }
                        }
                    });
                });
            }

            let value = form.value.trim().to_owned();
            let problem = match &form.kind {
                InputKind::RenameVm { .. } | InputKind::RenameCheckpoint { .. } if value.is_empty() => Some(t!("A name is required.")),
                InputKind::RenameVm { .. } if value.contains('/') => Some(t!("Use \"Move to folder\" to change the folder; names cannot contain /.")),
                InputKind::NewFolder { .. } if folders::normalize(&value).is_empty() => Some(t!("A folder name is required.")),
                InputKind::RenameFolder { path } if folders::normalize(&value).is_empty() || folders::is_within(&folders::normalize(&value), path) && folders::normalize(&value) != *path => {
                    Some(t!("Choose a folder path that is not inside the folder itself."))
                }
                _ => None,
            };
            if let Some(problem) = problem
                && !value.is_empty()
            {
                ui.label(RichText::new(problem).size(12.0).color(p.warn));
            }
            let (confirm, cancel) = footer(ui, &p, form.confirm, problem.is_none(), false);
            if (confirm || enter) && problem.is_none() {
                match form.kind.clone() {
                    InputKind::RenameVm { id, name } => {
                        let new_name = folders::join(&folders::folder_of(&name), &value);
                        if new_name != name {
                            self.cmds.push(Cmd::Run(Action::RenameVm { id, name, new_name }));
                        }
                    }
                    InputKind::MoveVm { id, name } => {
                        let new_name = folders::join(&value, &folders::leaf(&name));
                        if new_name != name {
                            self.cmds.push(Cmd::Run(Action::RenameVm { id, name, new_name }));
                        }
                    }
                    InputKind::NewFolder { parent } => {
                        let path = folders::normalize(&format!("{parent}/{value}"));
                        if !self.settings.extra_folders.contains(&path) {
                            self.settings.extra_folders.push(path.clone());
                            self.save_settings();
                        }
                        self.cmds.push(Cmd::Select(Selection::Folder(path)));
                    }
                    InputKind::RenameFolder { path } => {
                        let new_path = folders::normalize(&value);
                        if new_path != path {
                            let title = t!("Move folder {path} to {new_path}", path = path, new_path = new_path);
                            self.rebase_folder(&path, &new_path, title, true);
                        }
                    }
                    InputKind::RenameCheckpoint { id, checkpoint_id } => {
                        self.cmds.push(Cmd::Run(Action::RenameCheckpoint { id, checkpoint_id, new_name: value }));
                    }
                }
                return Outcome::Close;
            }
            if cancel { Outcome::Close } else { Outcome::Keep }
        })
    }
}
