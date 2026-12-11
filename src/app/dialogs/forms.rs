//! The larger dialogs: each is a form with its own state.

use super::{Outcome, button_row, footer, modal};
use crate::app::{App, Cmd, ISO_EXTENSIONS, PickKind, PickTarget, VHD_EXTENSIONS, widgets};
use crate::backend::Action;
use crate::folders;
use crate::model::*;
use crate::util::{GB, MB, file_name, fmt_bytes, join_path, parent_dir};
use eframe::egui::{self, RichText, Ui};
use egui_phosphor::regular as icons;

const GRID_SPACING: [f32; 2] = [20.0, 9.0];

fn field_label(ui: &mut Ui, text: &str) {
    ui.label(text);
}

// ---------------------------------------------------------------------------
// New virtual machine

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsPreset {
    Windows11,
    Windows,
    Linux,
    Other,
}

impl OsPreset {
    const ALL: [Self; 4] = [Self::Windows11, Self::Windows, Self::Linux, Self::Other];

    fn label(self) -> &'static str {
        match self {
            Self::Windows11 => "Windows 11",
            Self::Windows => t!("Windows 10 / Server"),
            Self::Linux => "Linux",
            Self::Other => t!("Other"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Windows11 | Self::Windows => icons::WINDOWS_LOGO,
            Self::Linux => icons::LINUX_LOGO,
            Self::Other => icons::CUBE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskChoice {
    Create,
    Existing,
    None,
}

pub struct NewVmForm {
    pub folder: String,
    pub name: String,
    pub preset: OsPreset,
    pub generation: u32,
    pub processor_count: u32,
    pub memory: u64,
    pub dynamic_memory: bool,
    pub switch_name: String,
    switch_chosen: bool,
    pub location: String,
    default_location: String,
    pub disk: DiskChoice,
    pub disk_size: u64,
    pub disk_path: String,
    pub iso: String,
    pub secure_boot: bool,
    pub secure_boot_template: String,
    pub tpm: bool,
    pub nested_virtualization: bool,
    pub automatic_checkpoints: bool,
    pub start_after_creation: bool,
    max_processors: u32,
    max_memory: u64,
    focused: bool,
    /// The name being typed for a template of these settings.
    template_name: Option<String>,
}

impl NewVmForm {
    pub fn new(folder: &str, host: Option<&HostInfo>) -> Self {
        let max_processors = host.map(|h| h.logical_processors).filter(|n| *n > 0).unwrap_or(64);
        let max_memory = host.map(|h| h.memory_capacity).filter(|n| *n > 0).unwrap_or(1024 * GB);
        let mut form = Self {
            folder: folder.to_owned(),
            name: String::new(),
            preset: OsPreset::Windows11,
            generation: 2,
            processor_count: (max_processors / 2).clamp(1, 4),
            memory: (4 * GB).min(max_memory),
            dynamic_memory: true,
            switch_name: String::new(),
            switch_chosen: false,
            location: String::new(),
            default_location: host.map(|h| h.default_vm_path.clone()).unwrap_or_default(),
            disk: DiskChoice::Create,
            disk_size: 127 * GB,
            disk_path: String::new(),
            iso: String::new(),
            secure_boot: true,
            secure_boot_template: "MicrosoftWindows".into(),
            tpm: true,
            nested_virtualization: false,
            automatic_checkpoints: false,
            start_after_creation: false,
            max_processors,
            max_memory,
            focused: false,
            template_name: None,
        };
        form.apply_preset(OsPreset::Windows11);
        form
    }

    /// Sets the firmware options an operating system family expects.
    pub fn apply_preset(&mut self, preset: OsPreset) {
        self.preset = preset;
        self.generation = 2;
        match preset {
            OsPreset::Windows11 => {
                self.secure_boot = true;
                self.secure_boot_template = "MicrosoftWindows".into();
                self.tpm = true;
                self.processor_count = self.processor_count.max(2.min(self.max_processors));
                self.memory = self.memory.max((4 * GB).min(self.max_memory));
            }
            OsPreset::Windows => {
                self.secure_boot = true;
                self.secure_boot_template = "MicrosoftWindows".into();
                self.tpm = false;
            }
            OsPreset::Linux => {
                self.secure_boot = true;
                self.secure_boot_template = "MicrosoftUEFICertificateAuthority".into();
                self.tpm = false;
            }
            OsPreset::Other => {
                self.secure_boot = false;
                self.tpm = false;
            }
        }
    }

    pub fn full_name(&self) -> String {
        folders::join(&folders::normalize(&self.folder), self.name.trim())
    }

    /// Why the form cannot be submitted yet, if it cannot.
    pub fn problem(&self, existing: &[VmSummary]) -> Option<String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Some(t!("Give the virtual machine a name.").into());
        }
        if name.contains('/') || name.contains('\\') {
            return Some("The name cannot contain / or \\ (put the folder in the Folder field).".into());
        }
        let full = self.full_name();
        if existing.iter().any(|vm| vm.name.eq_ignore_ascii_case(&full)) {
            return Some(t!("A virtual machine named \"{full}\" already exists.", full = full));
        }
        if self.disk == DiskChoice::Existing && self.disk_path.trim().is_empty() {
            return Some(t!("Choose the existing virtual hard disk to attach.").into());
        }
        if self.disk == DiskChoice::Create && self.disk_size < GB {
            return Some(t!("The new disk must be at least 1 GB.").into());
        }
        None
    }

    pub fn spec(&self) -> NewVmSpec {
        let gen2 = self.generation == 2;
        NewVmSpec {
            name: self.full_name(),
            generation: self.generation,
            processor_count: self.processor_count,
            memory_startup: self.memory,
            dynamic_memory: self.dynamic_memory,
            switch_name: self.switch_name.clone(),
            base_path: self.location.trim().to_owned(),
            disk: match self.disk {
                DiskChoice::Create => NewDisk::Create { size: self.disk_size },
                DiskChoice::Existing => NewDisk::Existing { path: self.disk_path.trim().to_owned() },
                DiskChoice::None => NewDisk::None,
            },
            iso_path: self.iso.trim().to_owned(),
            secure_boot: gen2 && self.secure_boot,
            secure_boot_template: self.secure_boot_template.clone(),
            tpm: gen2 && self.tpm,
            nested_virtualization: self.nested_virtualization,
            automatic_checkpoints: self.automatic_checkpoints,
            start_after_creation: self.start_after_creation,
            unattend: None,
        }
    }

    /// Takes over the settings of `spec` (from the easy setup or a
    /// template), keeping to what this PC allows.
    pub fn fill_from(&mut self, spec: &NewVmSpec) {
        let (folder, name) = folders::split(&spec.name);
        self.folder = folder;
        self.name = name;
        self.generation = if spec.generation == 1 { 1 } else { 2 };
        self.processor_count = spec.processor_count.clamp(1, self.max_processors);
        self.memory = spec.memory_startup.min(self.max_memory);
        self.dynamic_memory = spec.dynamic_memory;
        self.switch_name = spec.switch_name.clone();
        self.switch_chosen = true;
        self.location = spec.base_path.clone();
        match &spec.disk {
            NewDisk::Create { size } => {
                self.disk = DiskChoice::Create;
                self.disk_size = *size;
            }
            NewDisk::Existing { path } => {
                self.disk = DiskChoice::Existing;
                self.disk_path = path.clone();
            }
            NewDisk::None => self.disk = DiskChoice::None,
        }
        self.iso = spec.iso_path.clone();
        self.secure_boot = spec.secure_boot;
        if !spec.secure_boot_template.is_empty() {
            self.secure_boot_template = spec.secure_boot_template.clone();
        }
        self.tpm = spec.tpm;
        self.nested_virtualization = spec.nested_virtualization;
        self.automatic_checkpoints = spec.automatic_checkpoints;
        self.start_after_creation = spec.start_after_creation;
        self.preset = match (spec.secure_boot, spec.tpm, self.secure_boot_template.as_str()) {
            (true, true, "MicrosoftWindows") => OsPreset::Windows11,
            (true, false, "MicrosoftWindows") => OsPreset::Windows,
            (true, _, _) => OsPreset::Linux,
            _ => OsPreset::Other,
        };
    }

    /// The settings of this form as a configuration template.
    pub fn template(&self, name: &str) -> crate::templates::Template {
        crate::templates::Template {
            name: name.trim().to_owned(),
            description: String::new(),
            mode: crate::templates::TemplateMode::Config,
            created: crate::util::now_unix(),
            spec: self.spec(),
            ..Default::default()
        }
    }

    pub(super) fn body(&mut self, app: &mut App, ui: &mut Ui, cmds: &mut Vec<Cmd>) -> Outcome {
        let p = app.palette;
        let ctx = app.ctx.clone();
        let folder = folders::normalize(&self.folder);
        let usable: Vec<VSwitch> = app.switches_for(&folder).into_iter().cloned().collect();
        // Prefer the switch Windows ships with, which has internet access.
        if !self.switch_chosen && !app.switches.is_empty() {
            self.switch_name = app
                .internet_switch(&folder)
                .or_else(|| usable.first())
                .map(|s| s.name.clone())
                .unwrap_or_default();
            self.switch_chosen = true;
        }
        // A switch of another folder cannot be used from here.
        if !self.switch_name.is_empty() && !app.switches.is_empty() && !usable.iter().any(|s| s.name == self.switch_name) {
            self.switch_name.clear();
        }
        let existing_folders = app.folder_tree().all_paths();
        let problem = self.problem(&app.vms);

        egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 240.0).max(240.0)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            // Operating system presets
            ui.horizontal(|ui| {
                for preset in OsPreset::ALL {
                    let selected = self.preset == preset;
                    let text = RichText::new(widgets::icon_text(preset.icon(), preset.label()));
                    if ui.add(egui::Button::new(text).selected(selected)).clicked() {
                        self.apply_preset(preset);
                    }
                }
            });
            widgets::hint(ui, &p, match self.preset {
                OsPreset::Windows11 => t!("Secure Boot and a virtual TPM are enabled, as Windows 11 requires."),
                OsPreset::Windows => t!("Secure Boot with the Microsoft Windows template."),
                OsPreset::Linux => t!("Secure Boot with the Microsoft UEFI Certificate Authority template used by Linux distributions."),
                OsPreset::Other => t!("Secure Boot is off. Choose generation 1 for operating systems without UEFI support."),
            });

            egui::Grid::new("new-vm").num_columns(2).spacing(GRID_SPACING).show(ui, |ui| {
                field_label(ui, t!("Name"));
                let edit = ui.add(egui::TextEdit::singleline(&mut self.name).hint_text(t!("My virtual machine")).desired_width(380.0));
                if !self.focused {
                    edit.request_focus();
                    self.focused = true;
                }
                ui.end_row();

                field_label(ui, t!("Folder"));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.folder).hint_text(t!("Top level")).desired_width(250.0));
                    if !existing_folders.is_empty() {
                        egui::ComboBox::from_id_salt("new-vm-folder").selected_text(t!("Choose…")).width(110.0).show_ui(ui, |ui| {
                            if ui.selectable_label(self.folder.is_empty(), t!("Top level")).clicked() {
                                self.folder.clear();
                            }
                            for folder in &existing_folders {
                                if ui.selectable_label(self.folder == *folder, folder).clicked() {
                                    self.folder = folder.clone();
                                }
                            }
                        });
                    }
                });
                ui.end_row();

                field_label(ui, t!("Generation"));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.generation, 2, t!("Generation 2 (UEFI)"));
                    ui.selectable_value(&mut self.generation, 1, t!("Generation 1 (BIOS)"));
                });
                ui.end_row();

                field_label(ui, t!("Processors"));
                ui.horizontal(|ui| {
                    ui.add(egui::Slider::new(&mut self.processor_count, 1..=self.max_processors));
                    ui.label(RichText::new(t!("of {count}", count = self.max_processors)).color(p.text_dim));
                });
                ui.end_row();

                field_label(ui, t!("Memory"));
                ui.horizontal(|ui| {
                    widgets::size_gb(ui, &mut self.memory, 0.5..=(self.max_memory / GB).max(1) as f64);
                    ui.checkbox(&mut self.dynamic_memory, t!("Dynamic memory"));
                });
                ui.end_row();

                field_label(ui, t!("Network"));
                if super::new_vm::network_combo(ui, "new-vm-switch", &mut self.switch_name, &usable) {
                    self.switch_chosen = true;
                }
                ui.end_row();

                field_label(ui, t!("Hard disk"));
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.disk, DiskChoice::Create, t!("New disk"));
                        ui.selectable_value(&mut self.disk, DiskChoice::Existing, t!("Existing disk"));
                        ui.selectable_value(&mut self.disk, DiskChoice::None, t!("None"));
                    });
                    match self.disk {
                        DiskChoice::Create => {
                            ui.horizontal(|ui| {
                                let mut gb = (self.disk_size / GB).max(1);
                                if ui.add(egui::DragValue::new(&mut gb).range(1..=65536).suffix(format!(" {}", t!("GB")))).changed() {
                                    self.disk_size = gb * GB;
                                }
                                ui.label(RichText::new(t!("grows as it fills up")).size(12.0).color(p.text_dim));
                            });
                        }
                        DiskChoice::Existing => {
                            if widgets::path_field(ui, &mut self.disk_path, "C:\\VMs\\disk.vhdx", 340.0) {
                                cmds.push(Cmd::Pick(PickTarget::NewVmDisk, PickKind::File(t!("Virtual hard disks"), VHD_EXTENSIONS)));
                            }
                        }
                        DiskChoice::None => {}
                    }
                });
                ui.end_row();

                field_label(ui, t!("Install from"));
                if widgets::path_field(ui, &mut self.iso, t!("ISO image (optional)"), 340.0) {
                    cmds.push(Cmd::Pick(PickTarget::NewVmIso, PickKind::File(t!("Disc images"), ISO_EXTENSIONS)));
                }
                ui.end_row();
            });

            egui::CollapsingHeader::new(t!("More options")).id_salt("new-vm-more").show(ui, |ui| {
                egui::Grid::new("new-vm-more-grid").num_columns(2).spacing(GRID_SPACING).show(ui, |ui| {
                    field_label(ui, t!("Location"));
                    ui.vertical(|ui| {
                        let hint_text = if self.default_location.is_empty() { t!("Hyper-V default").to_owned() } else { self.default_location.clone() };
                        if widgets::path_field(ui, &mut self.location, &hint_text, 340.0) {
                            cmds.push(Cmd::Pick(PickTarget::NewVmLocation, PickKind::Folder));
                        }
                        widgets::hint(ui, &p, t!("Files are stored in a sub-folder that mirrors the folder and name above."));
                    });
                    ui.end_row();

                    field_label(ui, t!("Security"));
                    ui.add_enabled_ui(self.generation == 2, |ui| {
                        ui.vertical(|ui| {
                            ui.checkbox(&mut self.secure_boot, t!("Secure Boot"));
                            ui.checkbox(&mut self.tpm, t!("Trusted Platform Module (TPM 2.0)"));
                        });
                    });
                    ui.end_row();

                    field_label(ui, t!("Processor"));
                    ui.checkbox(&mut self.nested_virtualization, t!("Nested virtualization (run Hyper-V, WSL 2 or Docker inside)"));
                    ui.end_row();

                    field_label(ui, t!("Checkpoints"));
                    ui.checkbox(&mut self.automatic_checkpoints, t!("Take a checkpoint automatically at each start"));
                    ui.end_row();
                });
            });
            ui.checkbox(&mut self.start_after_creation, t!("Start the virtual machine once it is created"));
        });

        if let Some(problem) = &problem
            && !self.name.trim().is_empty()
        {
            ui.label(RichText::new(problem).size(12.5).color(p.warn));
        }

        // These settings can be kept as a template for later.
        let mut outcome = Outcome::Keep;
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if let Some(mut name) = self.template_name.take() {
                ui.label(t!("Template name"));
                ui.add(egui::TextEdit::singleline(&mut name).hint_text(t!("Web server")).desired_width(180.0));
                let existing = app.templates.find(&name).map(|t| t.mode);
                // A full template is not replaced by mere settings from here.
                let problem = crate::templates::name_problem(&name)
                    .or((existing == Some(crate::templates::TemplateMode::Full)).then(|| t!("A full template has this name.")));
                let label = if existing.is_some() { t!("Replace") } else { t!("Save") };
                let save = ui.add_enabled(problem.is_none(), egui::Button::new(label)).on_disabled_hover_text(problem.unwrap_or_default()).clicked();
                if save {
                    cmds.push(Cmd::SaveTemplate(self.template(&name)));
                } else if !ui.button(t!("Cancel")).clicked() {
                    self.template_name = Some(name);
                }
            } else if ui
                .button(widgets::icon_text(icons::STACK, t!("Save as template…")))
                .on_hover_text(t!("Keep these settings to create more virtual machines like this one"))
                .clicked()
            {
                self.template_name = Some(self.name.trim().to_owned());
            }
            button_row(ui, |ui| {
                if ui.add_enabled(problem.is_none(), widgets::primary(&p, t!("Create"))).clicked() {
                    cmds.push(Cmd::Run(Action::CreateVm(self.spec())));
                    outcome = Outcome::Close;
                }
                if ui.button(t!("Cancel")).clicked() {
                    outcome = Outcome::Close;
                }
            });
        });
        outcome
    }
}

// ---------------------------------------------------------------------------
// Import

#[derive(Default)]
pub struct ImportForm {
    pub path: String,
    pub mode: ImportMode,
}

impl ImportForm {
    pub(super) fn show(&mut self, app: &mut App) -> Outcome {
        let p = app.palette;
        let ctx = app.ctx.clone();
        let mut cmds = Vec::new();
        let outcome = modal(&ctx, &p, "import", icons::DOWNLOAD_SIMPLE, t!("Import virtual machine"), 560.0, true, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(t!("Exported virtual machine"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.path).hint_text(t!("Folder of an exported virtual machine, or its .vmcx file")).desired_width(390.0));
                if ui.button(widgets::icon_text(icons::FOLDER_OPEN, t!("Folder…"))).clicked() {
                    cmds.push(Cmd::Pick(PickTarget::ImportPath, PickKind::Folder));
                }
                if ui.button(t!("File…")).clicked() {
                    cmds.push(Cmd::Pick(PickTarget::ImportPath, PickKind::File(t!("Virtual machine configuration"), &["vmcx", "xml"])));
                }
            });
            ui.add_space(2.0);
            for mode in ImportMode::ALL {
                ui.radio_value(&mut self.mode, mode, mode.label());
            }
            widgets::hint(ui, &p, match self.mode {
                ImportMode::Register => t!("Uses the files where they are. Choose this when the export already sits where the virtual machine should live."),
                ImportMode::Restore => t!("Copies the files to this computer's default folders and keeps the virtual machine's identity."),
                ImportMode::Copy => t!("Copies the files and creates a new identity, so the same export can be imported several times."),
            });
            let (confirm, cancel) = footer(ui, &p, t!("Import"), !self.path.trim().is_empty(), false);
            if confirm {
                cmds.push(Cmd::Run(Action::ImportVm { path: self.path.trim().to_owned(), mode: self.mode }));
            }
            if confirm || cancel { Outcome::Close } else { Outcome::Keep }
        });
        app.cmds.extend(cmds);
        outcome
    }
}

// ---------------------------------------------------------------------------
// Virtual hard disks

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskTab {
    Existing,
    Create,
}

pub struct DiskForm {
    pub tab: DiskTab,
    /// The disk whose details are shown.
    pub path: String,
    path_input: String,
    resize_to: u64,
    resize_for: String,
    pub convert_destination: String,
    convert_kind: VhdKind,
    pub new_path: String,
    pub new_size: u64,
    pub new_kind: VhdKind,
    pub parent_path: String,
    /// `(vm id, vm display name)` to attach a newly created disk to.
    pub attach: Option<(String, String)>,
}

impl DiskForm {
    fn blank() -> Self {
        Self {
            tab: DiskTab::Existing,
            path: String::new(),
            path_input: String::new(),
            resize_to: 0,
            resize_for: String::new(),
            convert_destination: String::new(),
            convert_kind: VhdKind::Dynamic,
            new_path: String::new(),
            new_size: 127 * GB,
            new_kind: VhdKind::Dynamic,
            parent_path: String::new(),
            attach: None,
        }
    }

    pub fn edit(path: &str) -> Self {
        let mut form = Self::blank();
        form.set_path(path);
        form
    }

    pub fn create(path: &str, attach: Option<(String, String)>) -> Self {
        Self {
            tab: DiskTab::Create,
            new_path: path.to_owned(),
            attach,
            ..Self::blank()
        }
    }

    pub fn set_path(&mut self, path: &str) {
        self.path = path.trim().to_owned();
        self.path_input = self.path.clone();
        self.tab = DiskTab::Existing;
    }

    pub(super) fn show(&mut self, app: &mut App) -> Outcome {
        let p = app.palette;
        let ctx = app.ctx.clone();
        let mut cmds = Vec::new();
        let mut inspect = None;
        let info = app.vhd_cache.get(&self.path.to_lowercase()).cloned();
        let mounted = app.mounts.get(&self.path.to_lowercase()).cloned();
        let default_dir = app.host.as_ref().map(|h| h.default_vhd_path.clone()).unwrap_or_default();
        let mut close = false;

        let outcome = modal(&ctx, &p, "disks", icons::HARD_DRIVES, t!("Virtual hard disks"), 640.0, true, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, DiskTab::Existing, widgets::icon_text(icons::MAGNIFYING_GLASS, t!("Inspect and edit")));
                ui.selectable_value(&mut self.tab, DiskTab::Create, widgets::icon_text(icons::PLUS, t!("Create new")));
            });
            ui.separator();
            match self.tab {
                DiskTab::Existing => {
                    ui.horizontal(|ui| {
                        let edit = ui.add(egui::TextEdit::singleline(&mut self.path_input).hint_text(t!("Path to a .vhdx or .vhd file")).desired_width(440.0));
                        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button(icons::FOLDER_OPEN).on_hover_text(t!("Browse…")).clicked() {
                            cmds.push(Cmd::Pick(PickTarget::DiskOpen, PickKind::File(t!("Virtual hard disks"), VHD_EXTENSIONS)));
                        }
                        let typed = self.path_input.trim().to_owned();
                        if (ui.add_enabled(!typed.is_empty(), egui::Button::new(t!("Inspect"))).clicked() || enter) && !typed.is_empty() {
                            self.set_path(&typed);
                            inspect = Some(typed);
                        }
                    });
                    if self.path.is_empty() {
                        widgets::empty_state(ui, &p, icons::HARD_DRIVE, t!("Choose a virtual hard disk"), t!("Inspect it, change its size, compact, convert, merge or mount it."));
                        return Outcome::Keep;
                    }
                    match &info {
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(t!("Reading the disk…")).color(p.text_dim));
                            });
                        }
                        Some(Err(error)) => widgets::notice(ui, &p, icons::WARNING_CIRCLE, p.danger, error),
                        Some(Ok(vhd)) => self.existing_disk(ui, app, vhd, mounted.as_deref(), &mut cmds),
                    }
                }
                DiskTab::Create => {
                    if let Some((_, vm_name)) = &self.attach {
                        widgets::info(ui, &p, &t!("The new disk will be attached to {vm_name}.", vm_name = vm_name));
                    }
                    egui::Grid::new("new-disk").num_columns(2).spacing(GRID_SPACING).show(ui, |ui| {
                        field_label(ui, t!("File"));
                        if widgets::path_field(ui, &mut self.new_path, "C:\\VMs\\data.vhdx", 440.0) {
                            let suggested = if self.new_path.trim().is_empty() { "disk.vhdx".to_owned() } else { file_name(&self.new_path).to_owned() };
                            cmds.push(Cmd::Pick(PickTarget::DiskNewPath, PickKind::Save(suggested, t!("Virtual hard disks"), VHD_EXTENSIONS)));
                        }
                        ui.end_row();

                        field_label(ui, t!("Type"));
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                for kind in [VhdKind::Dynamic, VhdKind::Fixed, VhdKind::Differencing] {
                                    ui.selectable_value(&mut self.new_kind, kind, kind.label());
                                }
                            });
                            widgets::hint(ui, &p, match self.new_kind {
                                VhdKind::Dynamic => t!("Starts small and grows as data is written. The best choice for most uses."),
                                VhdKind::Fixed => t!("Reserves its full size up front for the most predictable performance."),
                                VhdKind::Differencing => t!("Stores only the changes made on top of a parent disk, which must stay unmodified."),
                            });
                        });
                        ui.end_row();

                        if self.new_kind == VhdKind::Differencing {
                            field_label(ui, t!("Parent disk"));
                            if widgets::path_field(ui, &mut self.parent_path, t!("The disk to build upon"), 440.0) {
                                cmds.push(Cmd::Pick(PickTarget::DiskParent, PickKind::File(t!("Virtual hard disks"), VHD_EXTENSIONS)));
                            }
                        } else {
                            field_label(ui, t!("Size"));
                            let mut gb = (self.new_size / GB).max(1);
                            if ui.add(egui::DragValue::new(&mut gb).range(1..=65536).suffix(format!(" {}", t!("GB")))).changed() {
                                self.new_size = gb * GB;
                            }
                        }
                        ui.end_row();
                    });
                    if self.new_path.trim().is_empty() && !default_dir.is_empty() {
                        widgets::hint(ui, &p, &t!("Hyper-V's default disk folder is {default_dir}", default_dir = default_dir));
                    }
                    let path = self.new_path.trim().to_owned();
                    let ready = !path.is_empty() && (self.new_kind != VhdKind::Differencing || !self.parent_path.trim().is_empty());
                    let (confirm, cancel) = footer(ui, &p, if self.attach.is_some() { t!("Create and attach") } else { t!("Create") }, ready, false);
                    if confirm {
                        // A bare file name lands in Hyper-V's default disk folder.
                        let path = if parent_dir(&path).is_empty() && !default_dir.is_empty() { join_path(&default_dir, &path) } else { path };
                        let path = super::with_extension(&path, "vhdx");
                        if let Some((vm_id, _)) = &self.attach {
                            app.attach_after_create.push((path.to_lowercase(), vm_id.clone()));
                        }
                        cmds.push(Cmd::Run(Action::CreateVhd {
                            path,
                            size: self.new_size,
                            kind: self.new_kind,
                            parent_path: self.parent_path.trim().to_owned(),
                        }));
                    }
                    close = confirm || cancel;
                }
            }
            Outcome::Keep
        });
        if let Some(path) = inspect {
            app.request_vhd_info(&path);
        }
        app.cmds.extend(cmds);
        if close { Outcome::Close } else { outcome }
    }

    fn existing_disk(&mut self, ui: &mut Ui, app: &App, vhd: &VhdInfo, mounted: Option<&[MountedVolume]>, cmds: &mut Vec<Cmd>) {
        let p = app.palette;
        let path = self.path.clone();
        if self.resize_for != path {
            self.resize_for = path.clone();
            self.resize_to = vhd.size;
            self.convert_destination.clear();
            self.convert_kind = if vhd.kind == "Fixed" { VhdKind::Dynamic } else { VhdKind::Fixed };
        }
        let busy = app.tasks.iter().any(|t| {
            t.state == crate::app::TaskState::Running
                && matches!(&t.action,
                    Action::ResizeVhd { path: q, .. } | Action::CompactVhd { path: q } | Action::MergeVhd { path: q } | Action::ConvertVhd { path: q, .. }
                    if q.eq_ignore_ascii_case(&path))
        });

        widgets::card_frame(&p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(file_name(&path)).size(15.0).strong());
                widgets::tag(ui, &p, &format!("{} {}", vhd.kind, vhd.format), p.accent);
                if vhd.attached {
                    widgets::tag(ui, &p, t!("In use"), p.warn).on_hover_text(t!("Attached to a virtual machine or mounted on this computer."));
                }
                if busy {
                    ui.spinner();
                }
            });
            egui::Grid::new("vhd-info").num_columns(2).spacing([20.0, 5.0]).show(ui, |ui| {
                widgets::kv(ui, &p, t!("Capacity"), fmt_bytes(vhd.size));
                let share = vhd.file_size as f64 * 100.0 / vhd.size.max(1) as f64;
                widgets::kv(ui, &p, t!("Size on this computer"), format!("{}  ({share:.0}%)", fmt_bytes(vhd.file_size)));
                if vhd.minimum_size > 0 {
                    widgets::kv(ui, &p, t!("Smallest possible capacity"), fmt_bytes(vhd.minimum_size));
                }
                if vhd.kind != "Fixed" {
                    widgets::kv(ui, &p, t!("Fragmentation"), format!("{}%", vhd.fragmentation));
                }
                if !vhd.parent_path.is_empty() {
                    widgets::kv(ui, &p, t!("Parent disk"), &vhd.parent_path);
                }
            });
        });

        ui.add_enabled_ui(!busy, |ui| {
            egui::Grid::new("vhd-tools").num_columns(2).spacing([20.0, 12.0]).show(ui, |ui| {
                // Resize
                ui.label(RichText::new(t!("Change capacity")).strong());
                ui.horizontal(|ui| {
                    let mut gb = (self.resize_to as f64 / GB as f64 * 10.0).round() / 10.0;
                    if ui.add(egui::DragValue::new(&mut gb).range(0.1..=65536.0).speed(0.5).max_decimals(1).suffix(format!(" {}", t!("GB")))).changed() {
                        self.resize_to = ((gb * 1024.0).round() as u64) * MB;
                    }
                    let changed = self.resize_to != vhd.size;
                    let shrinking = self.resize_to < vhd.size;
                    let label = if shrinking { t!("Shrink") } else { t!("Expand") };
                    if ui.add_enabled(changed, egui::Button::new(label)).clicked() {
                        cmds.push(Cmd::Run(Action::ResizeVhd { path: path.clone(), size: self.resize_to }));
                    }
                    let note = if shrinking {
                        t!("Shrink the partition inside the guest first; only free space at the end can be removed.")
                    } else {
                        t!("Afterwards, extend the partition inside the guest to use the new space.")
                    };
                    ui.label(RichText::new(icons::INFO).color(p.text_dim)).on_hover_text(note);
                });
                ui.end_row();

                // Compact
                if vhd.kind != "Fixed" {
                    ui.label(RichText::new(t!("Compact")).strong());
                    ui.horizontal(|ui| {
                        if ui.button(t!("Reclaim unused space")).on_hover_text(t!("Shrinks the file by releasing blocks the guest no longer uses.")).clicked() {
                            cmds.push(Cmd::Run(Action::CompactVhd { path: path.clone() }));
                        }
                        ui.label(RichText::new(t!("The disk must not be in use.")).size(12.0).color(p.text_dim));
                    });
                    ui.end_row();
                }

                // Merge
                if vhd.kind == "Differencing" {
                    ui.label(RichText::new(t!("Merge")).strong());
                    if ui.button(t!("Merge into parent")).on_hover_text(t!("Writes this disk's changes into its parent and deletes this file.")).clicked() {
                        cmds.push(Cmd::Dialog(super::Dialog::confirm(
                            t!("Merge into parent"),
                            t!("Merge {path} into {parent_path}? The parent disk is modified and this differencing disk is deleted.", path = file_name(&path), parent_path = file_name(&vhd.parent_path)),
                            t!("Merge"),
                            true,
                            Action::MergeVhd { path: path.clone() },
                        )));
                    }
                    ui.end_row();
                }

                // Convert
                ui.label(RichText::new(t!("Convert a copy")).strong());
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.convert_kind, VhdKind::Dynamic, t!("Dynamic"));
                        ui.selectable_value(&mut self.convert_kind, VhdKind::Fixed, t!("Fixed"));
                        ui.label(RichText::new(t!("The extension chooses VHDX or VHD.")).size(12.0).color(p.text_dim));
                    });
                    ui.horizontal(|ui| {
                        if widgets::path_field(ui, &mut self.convert_destination, t!("Destination file"), 340.0) {
                            let stem = file_name(&path).rsplit_once('.').map(|(stem, _)| stem.to_owned()).unwrap_or_default();
                            cmds.push(Cmd::Pick(PickTarget::DiskConvertDestination, PickKind::Save(format!("{stem}-copy.vhdx"), t!("Virtual hard disks"), VHD_EXTENSIONS)));
                        }
                        let destination = self.convert_destination.trim().to_owned();
                        let valid = !destination.is_empty() && !destination.eq_ignore_ascii_case(&path);
                        if ui.add_enabled(valid, egui::Button::new(t!("Convert"))).clicked() {
                            cmds.push(Cmd::Run(Action::ConvertVhd { path: path.clone(), destination, kind: self.convert_kind }));
                        }
                    });
                });
                ui.end_row();

                // Mount
                ui.label(RichText::new(t!("Browse files")).strong());
                ui.horizontal_wrapped(|ui| match mounted {
                    Some(volumes) => {
                        for volume in volumes {
                            let label = if volume.label.is_empty() { volume.root.clone() } else { format!("{}  {}", volume.root, volume.label) };
                            if ui.button(widgets::icon_text(icons::FOLDER_OPEN, &label)).clicked() {
                                cmds.push(Cmd::Run(Action::OpenPath { path: volume.root.clone() }));
                            }
                        }
                        if volumes.is_empty() {
                            ui.label(RichText::new(t!("Mounted; no readable volume.")).size(12.0).color(p.text_dim));
                        }
                        if ui.button(widgets::icon_text(icons::EJECT, t!("Dismount"))).clicked() {
                            cmds.push(Cmd::Run(Action::DismountVhd { path: path.clone() }));
                        }
                    }
                    None => {
                        if ui.button(t!("Mount read-only")).clicked() {
                            cmds.push(Cmd::Run(Action::MountVhd { path: path.clone(), read_only: true }));
                        }
                        if ui.button(t!("Mount read-write")).clicked() {
                            cmds.push(Cmd::Run(Action::MountVhd { path: path.clone(), read_only: false }));
                        }
                        if vhd.attached {
                            ui.label(RichText::new(t!("May fail while a virtual machine is using the disk.")).size(12.0).color(p.text_dim));
                        }
                    }
                });
                ui.end_row();
            });
        });
    }
}

// ---------------------------------------------------------------------------
// Hyper-V host settings

pub struct HostSettingsForm {
    pub vm_path: String,
    pub vhd_path: String,
    pub enhanced_session: bool,
}

impl HostSettingsForm {
    pub fn new(host: Option<&HostInfo>) -> Self {
        Self {
            vm_path: host.map(|h| h.default_vm_path.clone()).unwrap_or_default(),
            vhd_path: host.map(|h| h.default_vhd_path.clone()).unwrap_or_default(),
            enhanced_session: host.is_some_and(|h| h.enhanced_session_mode),
        }
    }

    pub(super) fn show(&mut self, app: &mut App) -> Outcome {
        let p = app.palette;
        let ctx = app.ctx.clone();
        let mut cmds = Vec::new();
        let outcome = modal(&ctx, &p, "host-settings", icons::GEAR_SIX, t!("Hyper-V settings"), 580.0, true, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            egui::Grid::new("host-settings").num_columns(2).spacing(GRID_SPACING).show(ui, |ui| {
                field_label(ui, t!("Virtual machines"));
                if widgets::path_field(ui, &mut self.vm_path, t!("Default folder for configuration files"), 380.0) {
                    cmds.push(Cmd::Pick(PickTarget::HostVmPath, PickKind::Folder));
                }
                ui.end_row();

                field_label(ui, t!("Virtual hard disks"));
                if widgets::path_field(ui, &mut self.vhd_path, t!("Default folder for disks"), 380.0) {
                    cmds.push(Cmd::Pick(PickTarget::HostVhdPath, PickKind::Folder));
                }
                ui.end_row();

                field_label(ui, t!("Console"));
                ui.checkbox(&mut self.enhanced_session, t!("Allow enhanced session mode (clipboard, audio, drive sharing)"));
                ui.end_row();
            });
            widgets::hint(ui, &p, t!("These are Hyper-V's own settings for this computer; they also apply to other Hyper-V tools."));
            let ready = !self.vm_path.trim().is_empty() && !self.vhd_path.trim().is_empty();
            let (confirm, cancel) = footer(ui, &p, t!("Save"), ready, false);
            if confirm {
                cmds.push(Cmd::Run(Action::SetHostSettings {
                    default_vm_path: self.vm_path.trim().to_owned(),
                    default_vhd_path: self.vhd_path.trim().to_owned(),
                    enhanced_session_mode: self.enhanced_session,
                }));
            }
            if confirm || cancel { Outcome::Close } else { Outcome::Keep }
        });
        app.cmds.extend(cmds);
        outcome
    }
}

// ---------------------------------------------------------------------------
// GPU acceleration

pub struct GpuForm {
    pub vm_id: String,
    pub vm_name: String,
    /// PnP device ID of the chosen host GPU.
    pub selected: String,
    pub resource_percent: u32,
    pub install_drivers: bool,
    /// Instance path of the GPU currently attached, when reconfiguring.
    current_instance: String,
    reconfigure: bool,
    chosen: bool,
}

impl GpuForm {
    pub fn new(vm: &VmSummary, current: Option<&GpuAdapter>) -> Self {
        Self {
            vm_id: vm.id.clone(),
            vm_name: vm.name.clone(),
            selected: String::new(),
            resource_percent: 50,
            install_drivers: true,
            current_instance: current.map(|a| a.instance_path.clone()).unwrap_or_default(),
            reconfigure: current.is_some(),
            chosen: false,
        }
    }

    /// The GPU to preselect: the one already attached, else the discrete one.
    pub fn default_gpu<'a>(gpus: &'a [HostGpu], current_instance: &str) -> Option<&'a HostGpu> {
        let usable = || gpus.iter().filter(|g| g.partitionable);
        usable()
            .find(|g| !current_instance.is_empty() && g.instance_path.eq_ignore_ascii_case(current_instance))
            .or_else(|| usable().find(|g| g.looks_discrete()))
            .or_else(|| usable().next())
    }

    pub(super) fn show(&mut self, app: &mut App) -> Outcome {
        let p = app.palette;
        let ctx = app.ctx.clone();
        let gpus = app.host_gpus.clone();
        if !self.chosen
            && let Some(Ok(list)) = &gpus
        {
            if let Some(gpu) = Self::default_gpu(list, &self.current_instance) {
                self.selected = gpu.pnp_device_id.clone();
            }
            self.chosen = true;
        }
        let mut cmds = Vec::new();
        let mut rescan = false;
        let title = t!("GPU acceleration for {vm_name}", vm_name = folders::leaf(&self.vm_name));
        let outcome = modal(&ctx, &p, "gpu", icons::GRAPHICS_CARD, &title, 620.0, true, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let list = match &gpus {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(t!("Looking for graphics cards…")).color(p.text_dim));
                    });
                    let (_, cancel) = footer(ui, &p, t!("Enable"), false, false);
                    return if cancel { Outcome::Close } else { Outcome::Keep };
                }
                Some(Err(error)) => {
                    widgets::notice(ui, &p, icons::WARNING_CIRCLE, p.danger, error);
                    if ui.button(t!("Try again")).clicked() {
                        rescan = true;
                    }
                    let (_, cancel) = footer(ui, &p, t!("Enable"), false, false);
                    return if cancel { Outcome::Close } else { Outcome::Keep };
                }
                Some(Ok(list)) => list,
            };

            ui.label(RichText::new(t!("Graphics card to share")).strong());
            for gpu in list {
                let selected = self.selected == gpu.pnp_device_id;
                let frame = widgets::card_frame(&p)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .stroke(egui::Stroke::new(if selected { 1.5 } else { 1.0 }, if selected { p.accent } else { p.stroke }));
                let response = frame
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add_enabled_ui(gpu.partitionable, |ui| {
                            ui.horizontal(|ui| {
                                let mut checked = selected;
                                ui.radio_value(&mut checked, true, "");
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(&gpu.name).strong());
                                        if gpu.looks_discrete() {
                                            widgets::tag(ui, &p, t!("Discrete"), p.running);
                                        } else {
                                            widgets::tag(ui, &p, t!("Integrated"), p.text_dim);
                                        }
                                        if !gpu.partitionable {
                                            widgets::tag(ui, &p, t!("Cannot be shared"), p.warn);
                                        }
                                    });
                                    let vram = if gpu.vram > 0 { t!("{size} video memory  ·  ", size = fmt_bytes(gpu.vram)) } else { String::new() };
                                    ui.label(RichText::new(format!("{vram}{}", t!("driver {version}", version = gpu.driver_version))).size(12.0).color(p.text_dim));
                                });
                            });
                        });
                    })
                    .response;
                if gpu.partitionable && response.interact(egui::Sense::click()).clicked() {
                    self.selected = gpu.pnp_device_id.clone();
                }
            }
            let chosen = list.iter().find(|g| g.partitionable && g.pnp_device_id == self.selected);
            if !list.iter().any(|g| g.partitionable) {
                widgets::warning(
                    ui,
                    &p,
                    t!("None of this computer's graphics cards can be partitioned. GPU sharing needs Windows 10 version 2004 or later (or Windows 11) and a recent WDDM driver from the GPU vendor."),
                );
                if ui.button(widgets::icon_text(icons::ARROWS_CLOCKWISE, t!("Scan again"))).clicked() {
                    rescan = true;
                }
            }

            ui.add_space(2.0);
            egui::Grid::new("gpu-options").num_columns(2).spacing(GRID_SPACING).show(ui, |ui| {
                field_label(ui, t!("Share of the GPU"));
                ui.horizontal(|ui| {
                    ui.add(egui::Slider::new(&mut self.resource_percent, 10..=100).suffix(" %").step_by(5.0));
                    if let Some(gpu) = chosen
                        && gpu.vram > 0
                    {
                        let vram = gpu.vram / 100 * self.resource_percent as u64;
                        ui.label(RichText::new(t!("up to {size} video memory", size = fmt_bytes(vram))).size(12.0).color(p.text_dim));
                    }
                });
                ui.end_row();

                field_label(ui, t!("Guest driver"));
                ui.vertical(|ui| {
                    ui.checkbox(&mut self.install_drivers, t!("Copy this computer's GPU driver into the guest (Windows guests)"));
                    widgets::hint(ui, &p, t!("The guest's system disk is mounted briefly and the driver files are placed where Windows looks for them. Untick for Linux guests or to do it by hand."));
                });
                ui.end_row();
            });

            widgets::card_frame(&p).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(t!("What setup changes")).strong());
                for line in [
                    t!("Attaches a GPU partition and sizes its video memory, encode, decode and compute budgets."),
                    t!("Enables guest-controlled cache types and reserves 1 GB low / 32 GB high memory-mapped I/O space."),
                    t!("Turns off automatic checkpoints and changes \"Save\" on host shutdown to \"Shut down\", because a virtual machine using a GPU cannot be saved or checkpointed while running."),
                ] {
                    ui.horizontal_top(|ui| {
                        ui.label(RichText::new(icons::CHECK).color(p.running));
                        ui.add(egui::Label::new(RichText::new(line).size(12.5)).wrap());
                    });
                }
            });

            let label = if self.reconfigure { t!("Apply") } else { t!("Enable") };
            let (confirm, cancel) = footer(ui, &p, label, chosen.is_some(), false);
            if confirm && let Some(gpu) = chosen {
                cmds.push(Cmd::Run(Action::EnableGpu {
                    id: self.vm_id.clone(),
                    name: self.vm_name.clone(),
                    setup: GpuSetup {
                        instance_path: gpu.instance_path.clone(),
                        pnp_device_id: gpu.pnp_device_id.clone(),
                        resource_percent: self.resource_percent,
                        install_drivers: self.install_drivers,
                    },
                }));
            }
            if confirm || cancel { Outcome::Close } else { Outcome::Keep }
        });
        if rescan {
            app.host_gpus = None;
            app.request_host_gpus(true);
        }
        app.cmds.extend(cmds);
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(name: &str, vram_gb: u64, partitionable: bool) -> HostGpu {
        HostGpu {
            name: name.into(),
            vram: vram_gb * GB,
            pnp_device_id: format!("PCI\\{name}"),
            instance_path: if partitionable { format!("\\\\?\\PCI#{name}") } else { String::new() },
            partitionable,
            ..HostGpu::default()
        }
    }

    #[test]
    fn the_discrete_gpu_is_preselected() {
        let gpus = vec![gpu("AMD Radeon(TM) Graphics", 0, true), gpu("NVIDIA GeForce RTX 4070", 12, true)];
        assert_eq!(GpuForm::default_gpu(&gpus, "").unwrap().name, "NVIDIA GeForce RTX 4070");
    }

    #[test]
    fn the_attached_gpu_wins_over_the_discrete_one() {
        let gpus = vec![gpu("AMD Radeon(TM) Graphics", 0, true), gpu("NVIDIA GeForce RTX 4070", 12, true)];
        let current = gpus[0].instance_path.clone();
        assert_eq!(GpuForm::default_gpu(&gpus, &current).unwrap().name, "AMD Radeon(TM) Graphics");
    }

    #[test]
    fn gpus_that_cannot_be_partitioned_are_never_preselected() {
        let gpus = vec![gpu("NVIDIA GeForce GTX 750", 4, false), gpu("Intel(R) UHD Graphics", 0, true)];
        assert_eq!(GpuForm::default_gpu(&gpus, "").unwrap().name, "Intel(R) UHD Graphics");
        assert!(GpuForm::default_gpu(&gpus[..1], "").is_none());
    }

    #[test]
    fn new_vm_names_are_validated() {
        let mut form = NewVmForm::new("Lab/Web", None);
        assert!(form.problem(&[]).is_some(), "an empty name is rejected");
        form.name = "a/b".into();
        assert!(form.problem(&[]).is_some(), "slashes belong in the folder field");
        form.name = " Frontend ".into();
        assert_eq!(form.problem(&[]), None);
        assert_eq!(form.full_name(), "Lab/Web/Frontend");
        let existing = vec![VmSummary { name: "lab/web/frontend".into(), ..VmSummary::default() }];
        assert!(form.problem(&existing).is_some(), "duplicates are rejected case-insensitively");
    }

    #[test]
    fn presets_configure_firmware() {
        let mut form = NewVmForm::new("", None);
        assert!(form.spec().tpm && form.spec().secure_boot, "Windows 11 needs TPM and Secure Boot");
        form.name = "x".into();
        form.apply_preset(OsPreset::Linux);
        let spec = form.spec();
        assert!(spec.secure_boot && !spec.tpm);
        assert_eq!(spec.secure_boot_template, "MicrosoftUEFICertificateAuthority");
        form.generation = 1;
        assert!(!form.spec().secure_boot, "generation 1 has no Secure Boot");
    }
}
