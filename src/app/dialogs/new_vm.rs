//! "New virtual machine": the easy setup, starting from a template, and the
//! form with every option.

use super::forms::NewVmForm;
use super::{Outcome, footer, modal, switches};
use crate::app::theme::Palette;
use crate::app::{App, Cmd, ISO_EXTENSIONS, PickKind, PickTarget, widgets};
use crate::backend::Action;
use crate::folders;
use crate::media::{self, IsoInfo, OsFamily, UnattendKind};
use crate::model::*;
use crate::templates::{Template, TemplateMode};
use crate::util::{GB, MB, fmt_bytes};
use eframe::egui::{self, RichText, Ui};
use egui_phosphor::regular as icons;

const GRID_SPACING: [f32; 2] = [20.0, 9.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewVmMode {
    Easy,
    Template,
    Custom,
}

/// What the easy setup can install.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EasyOs {
    Windows11,
    Windows10,
    WindowsServer,
    UbuntuDesktop,
    UbuntuServer,
    Debian,
    Kali,
    Mint,
    Fedora,
    Arch,
    Other,
}

/// The versions of Windows Server on offer, newest first: what each is
/// called and the image the application can download for it.
pub const SERVER_VERSIONS: [(&str, &str); 5] = [
    ("2025", "windows-server-2025"),
    ("2022", "windows-server-2022"),
    ("2019", "windows-server-2019"),
    ("2016", "windows-server-2016"),
    ("2012 R2", "windows-server-2012-r2"),
];

impl EasyOs {
    pub const ALL: [Self; 11] = [
        Self::Windows11,
        Self::Windows10,
        Self::WindowsServer,
        Self::UbuntuDesktop,
        Self::UbuntuServer,
        Self::Debian,
        Self::Kali,
        Self::Mint,
        Self::Fedora,
        Self::Arch,
        Self::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Windows11 => "Windows 11",
            Self::Windows10 => "Windows 10",
            Self::WindowsServer => "Windows Server",
            Self::UbuntuDesktop => "Ubuntu Desktop",
            Self::UbuntuServer => "Ubuntu Server",
            Self::Debian => "Debian",
            Self::Kali => "Kali Linux",
            Self::Mint => "Linux Mint",
            Self::Fedora => "Fedora",
            Self::Arch => "Arch Linux",
            Self::Other => t!("Something else"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Windows11 | Self::Windows10 | Self::WindowsServer => icons::WINDOWS_LOGO,
            Self::Other => icons::DISC,
            _ => icons::LINUX_LOGO,
        }
    }

    fn family(self) -> OsFamily {
        match self {
            Self::Windows11 | Self::Windows10 => OsFamily::Windows,
            Self::WindowsServer => OsFamily::WindowsServer,
            Self::UbuntuDesktop => OsFamily::UbuntuDesktop,
            Self::UbuntuServer => OsFamily::UbuntuServer,
            Self::Debian => OsFamily::Debian,
            Self::Kali => OsFamily::Kali,
            Self::Mint | Self::Fedora => OsFamily::Linux,
            Self::Arch => OsFamily::Arch,
            Self::Other => OsFamily::Unknown,
        }
    }

    /// The image the application can download for this, if any.
    /// `server` chooses among [`SERVER_VERSIONS`].
    pub fn download(self, server: usize) -> Option<&'static crate::fetch::ImageSource> {
        crate::fetch::source(match self {
            Self::Windows11 => "windows-11",
            Self::Windows10 => "windows-10",
            Self::WindowsServer => SERVER_VERSIONS.get(server)?.1,
            Self::UbuntuDesktop => "ubuntu-desktop",
            Self::UbuntuServer => "ubuntu-server",
            Self::Debian => "debian",
            Self::Kali => "kali",
            Self::Mint => "mint",
            Self::Fedora => "fedora",
            Self::Arch => "arch",
            Self::Other => return None,
        })
    }

    /// Where Microsoft offers the image for people who fetch it themselves.
    fn where_to_get(self) -> Option<&'static str> {
        match self {
            Self::Windows11 => Some("microsoft.com/software-download/windows11"),
            Self::Windows10 => Some("microsoft.com/software-download/windows10ISO"),
            Self::WindowsServer => Some("microsoft.com/evalcenter"),
            _ => None,
        }
    }
}

/// How big a new virtual machine is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sizing {
    pub processors: u32,
    pub memory: u64,
    pub disk: u64,
}

/// Sensible sizes for an operating system on a PC with this many
/// processors and this much memory.
pub fn sizing(os: EasyOs, host_processors: u32, host_memory: u64) -> Sizing {
    let host_processors = host_processors.max(1);
    let half = (host_processors / 2).max(1);
    let small = matches!(os, EasyOs::UbuntuServer | EasyOs::Debian | EasyOs::Arch);
    let processors = if small { half.min(2) } else { half.clamp(2.min(host_processors), 4) };

    let roomy = host_memory >= 16 * GB;
    let wanted = match os {
        EasyOs::Windows11 | EasyOs::Windows10 => if roomy { 8 * GB } else { 4 * GB },
        EasyOs::WindowsServer | EasyOs::UbuntuDesktop | EasyOs::Kali | EasyOs::Mint | EasyOs::Fedora | EasyOs::Other => 4 * GB,
        EasyOs::UbuntuServer | EasyOs::Debian | EasyOs::Arch => 2 * GB,
    };
    // Never more than half of what the PC has, in steps of 512 MB.
    let half_of_host = host_memory / 2 / (512 * MB) * (512 * MB);
    let memory = if host_memory == 0 { wanted } else { wanted.min(half_of_host).max(GB) };

    let disk = match os {
        EasyOs::Windows11 | EasyOs::Windows10 | EasyOs::WindowsServer => 127 * GB,
        EasyOs::UbuntuServer | EasyOs::Debian | EasyOs::Arch => 32 * GB,
        _ => 64 * GB,
    };
    Sizing { processors, memory, disk }
}

/// `wanted`, or `wanted (2)`, `wanted (3)` … if that name is taken in `folder`.
pub fn free_name(wanted: &str, folder: &str, vms: &[VmSummary]) -> String {
    let taken = |name: &str| {
        let full = folders::join(folder, name);
        vms.iter().any(|vm| vm.name.eq_ignore_ascii_case(&full))
    };
    if !taken(wanted) {
        return wanted.to_owned();
    }
    (2..).map(|n| format!("{wanted} ({n})")).find(|name| !taken(name)).unwrap_or_else(|| wanted.to_owned())
}

pub struct EasyForm {
    pub folder: String,
    pub os: EasyOs,
    /// Which of [`SERVER_VERSIONS`], when Windows Server is chosen.
    pub server: usize,
    /// The language of an image from Microsoft ("fr-fr"). Empty until one is
    /// chosen: then the language of this PC is offered.
    pub language: String,
    pub name: String,
    name_touched: bool,
    pub internet: bool,
    /// Download the image (where that is possible) instead of using a file.
    pub download: bool,
    pub iso: String,
    /// The file that was last looked at, and what it turned out to be.
    inspected: (String, Option<IsoInfo>),
    /// Answer the installer's questions for the user.
    pub automatic: bool,
    pub user: String,
    pub password: String,
    reveal: bool,
    pub home_edition: bool,
    pub start: bool,
    host_processors: u32,
    host_memory: u64,
    culture: String,
    time_zone: String,
}

impl EasyForm {
    pub fn new(folder: &str, host: Option<&HostInfo>) -> Self {
        Self {
            folder: folders::normalize(folder),
            os: EasyOs::Windows11,
            server: 0,
            language: String::new(),
            name: String::new(),
            name_touched: false,
            internet: true,
            download: true,
            iso: String::new(),
            inspected: (String::new(), None),
            automatic: true,
            user: String::new(),
            password: String::new(),
            reveal: false,
            home_edition: false,
            start: true,
            host_processors: host.map(|h| h.logical_processors).unwrap_or(0),
            host_memory: host.map(|h| h.memory_capacity).unwrap_or(0),
            culture: host.map(|h| h.culture.clone()).unwrap_or_default(),
            time_zone: host.map(|h| h.time_zone.clone()).unwrap_or_default(),
        }
    }

    pub fn set_iso(&mut self, path: &str) {
        self.iso = path.to_owned();
        self.download = false;
    }

    /// Chooses a file and says what its label is without reading it: for
    /// the screenshot tour, whose files do not exist.
    pub fn set_iso_labelled(&mut self, path: &str, label: &str) {
        self.set_iso(path);
        self.inspected = (self.iso.clone(), Some(media::identify(label)));
    }

    /// The image the application can download for what is chosen.
    pub fn source(&self) -> Option<&'static crate::fetch::ImageSource> {
        self.os.download(self.server)
    }

    fn downloading(&self) -> bool {
        self.download && self.source().is_some()
    }

    /// The language an image from Microsoft is downloaded in: the one that
    /// was chosen if this image exists in it, else the one closest to the
    /// language of this PC. Empty for other images.
    pub fn download_language(&self) -> &'static str {
        let Some(microsoft) = self.source().and_then(|source| source.microsoft()) else {
            return "";
        };
        microsoft
            .languages()
            .into_iter()
            .find(|language| *language == self.language)
            .unwrap_or_else(|| microsoft.best_language(&self.culture))
    }

    /// What the virtual machine is called unless the user says otherwise.
    fn default_name(&self) -> String {
        match (self.os, SERVER_VERSIONS.get(self.server)) {
            (EasyOs::WindowsServer, Some((version, _))) => format!("Windows Server {version}"),
            _ => self.os.label().to_owned(),
        }
    }

    /// Whether Windows is installed from an image that takes no key: an
    /// evaluation image from Microsoft, or a file that says it is one.
    fn keyless(&self) -> bool {
        if self.downloading() {
            self.source().is_some_and(|source| source.microsoft().is_some())
        } else {
            self.detected().is_some_and(|info| info.keyless)
        }
    }

    /// Microsoft no longer gives this version security updates.
    fn retired(&self) -> bool {
        match self.os {
            EasyOs::Windows10 => true,
            EasyOs::WindowsServer => SERVER_VERSIONS.get(self.server).is_some_and(|(version, _)| *version == "2012 R2"),
            _ => false,
        }
    }

    /// What the chosen file says it is, if it could be read.
    fn detected(&self) -> Option<&IsoInfo> {
        if self.downloading() { None } else { self.inspected.1.as_ref() }
    }

    /// What will be installed: what the file says, or else what was chosen.
    pub fn family(&self) -> OsFamily {
        match self.detected() {
            Some(info) if info.family != OsFamily::Unknown => info.family,
            _ => self.os.family(),
        }
    }

    /// Whether the installer's questions can be answered for the user.
    pub fn unattend_kind(&self) -> Option<UnattendKind> {
        self.family().unattended()
    }

    pub fn sizing(&self) -> Sizing {
        sizing(self.os, self.host_processors, self.host_memory)
    }

    fn user_problem(&self) -> Option<&'static str> {
        match self.unattend_kind()? {
            UnattendKind::Windows => media::windows_user_problem(&self.user),
            UnattendKind::Ubuntu => media::linux_user_problem(&self.user),
        }
    }

    /// Why the virtual machine cannot be created yet, if it cannot.
    pub fn problem(&self, vms: &[VmSummary]) -> Option<String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Some(t!("Give the virtual machine a name.").to_owned());
        }
        if name.contains('/') || name.contains('\\') {
            return Some(t!("The name cannot contain / or \\.").to_owned());
        }
        let full = folders::join(&self.folder, name);
        if vms.iter().any(|vm| vm.name.eq_ignore_ascii_case(&full)) {
            return Some(t!("A virtual machine named \"{name}\" already exists.", name = full));
        }
        if !self.downloading() {
            if self.iso.trim().is_empty() {
                return Some(t!("Choose the installation image (an .iso file).").to_owned());
            }
            if self.detected().is_some_and(|info| info.arm) {
                return Some(t!("This image is for ARM processors and cannot start on this PC.").to_owned());
            }
        }
        if self.automatic && self.unattend_kind().is_some() {
            if let Some(problem) = self.user_problem() {
                return Some(problem.to_owned());
            }
            if self.password.is_empty() {
                return Some(t!("Enter a password for the new account.").to_owned());
            }
        }
        None
    }

    /// The virtual machine this form describes. `internet_switch` is the
    /// switch that gives internet access, if there is one.
    pub fn spec(&self, internet_switch: Option<&str>) -> NewVmSpec {
        let sizing = self.sizing();
        let family = self.family();
        let windows = family.is_windows();
        let name = self.name.trim();
        let unattend = match self.unattend_kind() {
            Some(kind) if self.automatic => Some(Unattend {
                os: match kind {
                    UnattendKind::Ubuntu => UnattendOs::Ubuntu,
                    UnattendKind::Windows if self.keyless() => UnattendOs::WindowsEvaluation,
                    UnattendKind::Windows if self.home_edition => UnattendOs::WindowsHome,
                    UnattendKind::Windows => UnattendOs::WindowsPro,
                },
                user: self.user.trim().to_owned(),
                password: self.password.clone(),
                computer_name: media::computer_name(name),
                // The language Setup itself speaks has to be one the image has.
                media_language: self
                    .detected()
                    .and_then(|info| info.language.clone())
                    .or_else(|| media::language_tag(self.download_language()))
                    .unwrap_or_else(|| self.culture.clone()),
                locale: self.culture.clone(),
                time_zone: self.time_zone.clone(),
            }),
            _ => None,
        };
        NewVmSpec {
            name: folders::join(&self.folder, name),
            generation: 2,
            processor_count: sizing.processors,
            memory_startup: sizing.memory,
            dynamic_memory: true,
            switch_name: if self.internet { internet_switch.unwrap_or_default().to_owned() } else { String::new() },
            base_path: String::new(),
            disk: NewDisk::Create { size: sizing.disk },
            iso_path: if self.downloading() { String::new() } else { self.iso.trim().to_owned() },
            // Arch Linux's installation image is not signed for Secure Boot.
            secure_boot: !matches!(family, OsFamily::Unknown | OsFamily::Arch),
            secure_boot_template: if windows { "MicrosoftWindows" } else { "MicrosoftUEFICertificateAuthority" }.into(),
            // Windows 11 insists on a TPM; other versions of Windows are
            // happy to have one.
            tpm: self.os == EasyOs::Windows11 || (self.os == EasyOs::Other && family == OsFamily::Windows),
            nested_virtualization: false,
            automatic_checkpoints: false,
            start_after_creation: self.start,
            unattend,
        }
    }

    fn summary(&self) -> String {
        let spec = self.spec(None);
        let mut parts = vec![
            t!("{count} processors", count = spec.processor_count),
            t!("{size} memory", size = fmt_bytes(spec.memory_startup)),
            t!("{size} disk", size = fmt_bytes(self.sizing().disk)),
        ];
        if spec.secure_boot {
            parts.push(t!("Secure Boot").to_owned());
        }
        if spec.tpm {
            parts.push(t!("TPM").to_owned());
        }
        parts.join(" · ")
    }

    /// Draws the form. Returns the settings to continue with in the form
    /// with every option, if the user asked for that.
    fn body(&mut self, app: &mut App, ui: &mut Ui, cmds: &mut Vec<Cmd>) -> (Outcome, Option<NewVmSpec>) {
        let p = app.palette;
        if !self.name_touched {
            self.name = free_name(&self.default_name(), &self.folder, &app.vms);
        }
        if self.inspected.0 != self.iso {
            let path = self.iso.trim();
            let info = if path.is_empty() { None } else { media::inspect(std::path::Path::new(path)) };
            self.inspected = (self.iso.clone(), info);
        }
        let internet_switch = app.internet_switch(&self.folder).cloned();
        let images_folder = app.images_folder();
        let mut customise = None;

        let mut divider = 0.0;
        // A small window, or a language with longer words: the form scrolls
        // and the buttons under it stay in reach.
        let room = (ui.ctx().content_rect().height() - 230.0).max(220.0);
        egui::ScrollArea::vertical().id_salt("easy-form").max_height(room).show(ui, |ui| {
            let columns = ui.horizontal_top(|ui| {
                // What to install.
                ui.vertical(|ui| {
                    ui.set_width(170.0);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for os in EasyOs::ALL {
                        let text = widgets::icon_text(os.icon(), os.label());
                        let button = egui::Button::new(text).selected(self.os == os).min_size(egui::vec2(170.0, 30.0));
                        if ui.add(button).clicked() && self.os != os {
                            self.os = os;
                            self.download = self.source().is_some() && self.iso.trim().is_empty();
                        }
                    }
                });
                divider = column_gap(ui);

                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    egui::Grid::new("easy-vm").num_columns(2).spacing(GRID_SPACING).show(ui, |ui| {
                        ui.label(t!("Name"));
                        ui.vertical(|ui| {
                            if ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(330.0)).changed() {
                                self.name_touched = true;
                            }
                            if !self.folder.is_empty() {
                                widgets::hint(ui, &p, &t!("In the folder {folder}", folder = self.folder));
                            }
                        });
                        ui.end_row();

                        ui.label(t!("Install from"));
                        ui.vertical(|ui| self.image_ui(ui, &p, &images_folder, cmds));
                        ui.end_row();

                        ui.label(t!("Internet"));
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(t!("Should the virtual machine have internet?"));
                                ui.selectable_value(&mut self.internet, true, t!("Yes"));
                                ui.selectable_value(&mut self.internet, false, t!("No"));
                            });
                            match (&internet_switch, self.internet) {
                                (Some(switch), true) => {
                                    widgets::hint(ui, &p, &t!("Connected through {switch}.", switch = switches::display_name(switch)));
                                }
                                (None, true) => {
                                    ui.label(RichText::new(t!("There is no switch with internet access here. The virtual machine starts unconnected; add one under Switches.")).size(12.5).color(p.warn));
                                }
                                (_, false) => widgets::hint(ui, &p, t!("No network adapter is connected. This can be changed later.")),
                            }
                        });
                        ui.end_row();

                        if let Some(kind) = self.unattend_kind() {
                            ui.label(t!("Setup"));
                            ui.vertical(|ui| self.account_ui(ui, &p, kind));
                            ui.end_row();
                        }

                        ui.label(t!("Size"));
                        ui.vertical(|ui| {
                            // Wrapped, so that a long summary (other languages) does
                            // not make the dialog wider than its title bar.
                            ui.set_max_width(400.0);
                            ui.add(egui::Label::new(RichText::new(self.summary()).color(p.text_dim)).wrap());
                            if ui.link(t!("Change…")).on_hover_text(t!("Continue with every option")).clicked() {
                                customise = Some(self.spec(internet_switch.as_ref().map(|s| s.name.as_str())));
                            }
                        });
                        ui.end_row();
                    });
                    ui.checkbox(&mut self.start, t!("Start the virtual machine once it is created"));
                });
            });
            column_line(ui, &p, divider, columns.response.rect);
        });

        let problem = self.problem(&app.vms);
        if let Some(problem) = &problem
            && !self.name.trim().is_empty()
        {
            ui.label(RichText::new(problem).size(12.5).color(p.warn));
        }
        let confirm_text = if self.downloading() { t!("Download and create") } else { t!("Create") };
        let (confirm, cancel) = footer(ui, &p, confirm_text, problem.is_none(), false);
        if confirm {
            let spec = self.spec(internet_switch.as_ref().map(|s| s.name.as_str()));
            match self.source() {
                Some(source) if self.downloading() => cmds.push(Cmd::Install {
                    spec,
                    source: source.id.to_owned(),
                    language: self.download_language().to_owned(),
                }),
                _ => cmds.push(Cmd::Run(Action::CreateVm(spec))),
            }
            // The password has done its job.
            self.password.clear();
        }
        let outcome = if confirm || cancel { Outcome::Close } else { Outcome::Keep };
        (outcome, customise)
    }

    fn image_ui(&mut self, ui: &mut Ui, p: &Palette, images_folder: &str, cmds: &mut Vec<Cmd>) {
        ui.spacing_mut().item_spacing.y = 5.0;
        if self.os == EasyOs::WindowsServer {
            ui.horizontal(|ui| {
                ui.label(t!("Version"));
                for (index, (version, _)) in SERVER_VERSIONS.iter().enumerate() {
                    ui.selectable_value(&mut self.server, index, *version);
                }
            });
        }
        if self.retired() {
            ui.label(RichText::new(t!("Microsoft no longer supports this version: it gets no security updates.")).size(12.5).color(p.warn));
        }
        if let Some(source) = self.source() {
            ui.radio_value(&mut self.download, true, t!("Download it for me"));
            if self.download {
                ui.indent("easy-download", |ui| {
                    // Never wider than the rest of the form.
                    ui.set_max_width(400.0);
                    match source.microsoft() {
                        Some(microsoft) => {
                            let current = self.download_language();
                            ui.horizontal(|ui| {
                                ui.label(t!("Language"));
                                egui::ComboBox::from_id_salt("easy-language")
                                    .selected_text(crate::fetch::language_name(current))
                                    .show_ui(ui, |ui| {
                                        for language in microsoft.languages() {
                                            let name = crate::fetch::language_name(language);
                                            if ui.selectable_label(language == current, name).clicked() {
                                                self.language = language.to_owned();
                                            }
                                        }
                                    });
                            });
                            widgets::hint(ui, p, &t!(
                                "{title}, about {size}. An evaluation copy from Microsoft: it works for {days} days and is meant for trying things out.",
                                title = source.title,
                                size = fmt_bytes(source.approx_size),
                                days = microsoft.days
                            ));
                            widgets::hint(ui, p, t!("Microsoft publishes no signature or checksum for this image, so it cannot be verified the way the Linux images are. It is downloaded from Microsoft's own servers only, must arrive complete and must be a Windows installation disc; its SHA-256 is shown at the end."));
                            ui.label(RichText::new(t!("Kept in {folder}", folder = images_folder)).size(12.0).color(p.text_dim));
                        }
                        None => {
                            widgets::hint(ui, p, &t!(
                                "{title}, about {size}. Before it is used, the file is checked against the signature of {owner}; a file that does not pass is deleted.",
                                title = source.title,
                                size = fmt_bytes(source.approx_size),
                                owner = source.publisher()
                            ));
                            let keys = source.keys();
                            let fingerprints: Vec<String> = keys.iter().map(|key| crate::fetch::verify::spaced(key.fingerprint)).collect();
                            ui.label(RichText::new(t!("Kept in {folder}", folder = images_folder)).size(12.0).color(p.text_dim)).on_hover_text(t!(
                                "The signing key is built into this application:\n{fingerprint}\nIt can be compared with {page}",
                                fingerprint = fingerprints.join("\n"),
                                page = keys.first().map_or("", |key| key.documented_at)
                            ));
                        }
                    }
                });
            }
            ui.radio_value(&mut self.download, false, t!("Use a file I already have"));
            if self.download {
                return;
            }
        }
        if widgets::path_field(ui, &mut self.iso, t!("Installation image (.iso)"), 300.0) {
            cmds.push(Cmd::Pick(PickTarget::NewVmIso, PickKind::File(t!("Disc images"), ISO_EXTENSIONS)));
        }
        if let Some(address) = self.os.where_to_get()
            && self.iso.trim().is_empty()
        {
            ui.horizontal(|ui| {
                widgets::hint(ui, p, &t!("Microsoft offers the image at {address}", address = address));
                if ui.small_button(icons::COPY).on_hover_text(t!("Copy the address")).clicked() {
                    ui.ctx().copy_text(format!("https://www.{address}"));
                }
            });
        }
        if self.iso.trim().is_empty() {
            return;
        }
        match self.detected() {
            Some(info) if info.arm => {
                ui.label(RichText::new(t!("This image is for ARM processors and cannot start on this PC.")).size(12.5).color(p.danger));
            }
            Some(info) if info.family != OsFamily::Unknown => {
                let what = match info.family {
                    OsFamily::Windows => "Windows",
                    OsFamily::WindowsServer => "Windows Server",
                    OsFamily::UbuntuDesktop => "Ubuntu",
                    OsFamily::UbuntuServer => "Ubuntu Server",
                    OsFamily::Debian => "Debian",
                    OsFamily::Kali => "Kali Linux",
                    OsFamily::Arch => "Arch Linux",
                    _ => "Linux",
                };
                let text = match &info.language {
                    Some(language) => t!("Recognised as {what} ({language}).", what = what, language = language),
                    None => t!("Recognised as {what}.", what = what),
                };
                widgets::hint(ui, p, &text);
                // Microsoft publishes checksums for the images of its
                // download pages, and for nothing else.
                if info.family == OsFamily::Windows
                    && !info.keyless
                    && ui
                        .link(t!("Check it against Microsoft's checksums"))
                        .on_hover_text(t!("Computes the SHA-256 of the file and compares it with the ones Microsoft publishes for the Windows 11 and Windows 10 images of its download pages. The result appears under Activity."))
                        .clicked()
                {
                    cmds.push(Cmd::Run(Action::CheckImage {
                        path: self.iso.trim().to_owned(),
                        cancel: crate::fetch::CancelFlag::default(),
                    }));
                }
                let chosen = self.os.family();
                if chosen != OsFamily::Unknown && chosen.is_windows() != info.family.is_windows() {
                    ui.label(RichText::new(t!("That is not what was chosen on the left; the virtual machine is set up for what the image contains.")).size(12.5).color(p.warn));
                }
            }
            Some(_) => widgets::hint(ui, p, t!("The image was not recognised; it is used as it is.")),
            None => widgets::hint(ui, p, t!("The file could not be read as a disc image yet.")),
        }
    }

    fn account_ui(&mut self, ui: &mut Ui, p: &Palette, kind: UnattendKind) {
        ui.spacing_mut().item_spacing.y = 6.0;
        let what = match kind {
            UnattendKind::Windows => t!("Install Windows without asking questions"),
            UnattendKind::Ubuntu => t!("Install Ubuntu without asking questions"),
        };
        ui.checkbox(&mut self.automatic, what);
        if !self.automatic {
            widgets::hint(ui, p, t!("The installer asks for everything itself, in the console."));
            return;
        }
        egui::Grid::new("easy-account").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label(t!("User name"));
            let hint = if kind == UnattendKind::Ubuntu { "sam" } else { "Sam" };
            ui.add(egui::TextEdit::singleline(&mut self.user).hint_text(hint).desired_width(200.0));
            ui.end_row();
            ui.label(t!("Password"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.password).password(!self.reveal).desired_width(200.0));
                let icon = if self.reveal { icons::EYE_SLASH } else { icons::EYE };
                if ui.small_button(icon).on_hover_text(t!("Show or hide the password")).clicked() {
                    self.reveal = !self.reveal;
                }
            });
            ui.end_row();
            if kind == UnattendKind::Windows && !self.keyless() {
                ui.label(t!("Edition"));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.home_edition, false, "Pro");
                    ui.selectable_value(&mut self.home_edition, true, "Home");
                });
                ui.end_row();
            }
        });
        if !self.user.is_empty()
            && let Some(problem) = self.user_problem()
        {
            ui.label(RichText::new(problem).size(12.5).color(p.warn));
        }
        let note = match kind {
            UnattendKind::Windows if self.keyless() => t!("The answers, password included, go on a small setup disc next to the virtual machine. Remove it when Windows is installed; the Overview offers that. This image holds one edition and needs no product key."),
            UnattendKind::Windows => t!("The answers, password included, go on a small setup disc next to the virtual machine. Remove it when Windows is installed; the Overview offers that. Windows is installed without a product key and can be activated later."),
            UnattendKind::Ubuntu => t!("The answers go on a small setup disc next to the virtual machine; the password is stored scrambled. The installer asks once whether to continue. Remove the disc when Ubuntu is installed; the Overview offers that."),
        };
        widgets::hint(ui, p, note);
    }
}

/// Creating a virtual machine from a saved template.
pub struct FromTemplateForm {
    pub folder: String,
    /// The name of the chosen template.
    pub selected: String,
    pub name: String,
    name_touched: bool,
    pub processors: u32,
    pub memory: u64,
    pub dynamic_memory: bool,
    pub switch_name: String,
    pub start: bool,
    /// The template the fields above were last filled in from.
    filled_from: String,
    max_processors: u32,
    max_memory: u64,
}

impl FromTemplateForm {
    pub fn new(folder: &str, host: Option<&HostInfo>) -> Self {
        Self {
            folder: folders::normalize(folder),
            selected: String::new(),
            name: String::new(),
            name_touched: false,
            processors: 2,
            memory: 4 * GB,
            dynamic_memory: true,
            switch_name: String::new(),
            start: false,
            filled_from: String::new(),
            max_processors: host.map(|h| h.logical_processors).filter(|n| *n > 0).unwrap_or(64),
            max_memory: host.map(|h| h.memory_capacity).filter(|n| *n > 0).unwrap_or(1024 * GB),
        }
    }

    /// Takes over what the template says, keeping to what this PC and this
    /// folder allow.
    fn fill(&mut self, template: &Template, usable_switches: &[&VSwitch]) {
        self.filled_from = template.name.clone();
        self.processors = template.spec.processor_count.clamp(1, self.max_processors);
        self.memory = template.spec.memory_startup.min(self.max_memory);
        self.dynamic_memory = template.spec.dynamic_memory;
        let wanted = &template.spec.switch_name;
        self.switch_name = if usable_switches.iter().any(|s| s.name == *wanted) { wanted.clone() } else { String::new() };
    }

    /// The request this form stands for.
    pub fn action(&self, template: &Template) -> Action {
        let mut spec = template.spec_for(&self.folder, &self.name);
        spec.processor_count = self.processors;
        spec.memory_startup = self.memory;
        spec.dynamic_memory = self.dynamic_memory;
        spec.switch_name = self.switch_name.clone();
        spec.start_after_creation = self.start;
        match template.mode {
            TemplateMode::Config => Action::CreateVm(spec),
            TemplateMode::Full => Action::CreateFromTemplate {
                template: template.name.clone(),
                template_path: template.path.clone(),
                spec,
            },
        }
    }

    fn body(&mut self, app: &mut App, ui: &mut Ui, cmds: &mut Vec<Cmd>) -> Outcome {
        let p = app.palette;
        let templates = app.templates.templates.clone();
        if templates.is_empty() {
            widgets::empty_state(
                ui,
                &p,
                icons::STACK,
                t!("No templates yet"),
                t!("Save one from a virtual machine's menu (Save as template…), or from the form with every option."),
            );
            let (_, cancel) = footer(ui, &p, t!("Create"), false, false);
            return if cancel { Outcome::Close } else { Outcome::Keep };
        }
        if !templates.iter().any(|t| t.name == self.selected) {
            self.selected = templates[0].name.clone();
        }
        let template = templates.iter().find(|t| t.name == self.selected).cloned().expect("selected above");
        let usable: Vec<VSwitch> = app.switches_for(&self.folder).into_iter().cloned().collect();
        if self.filled_from != template.name {
            self.fill(&template, &usable.iter().collect::<Vec<_>>());
        }
        if !self.name_touched {
            self.name = free_name(&template.name, &self.folder, &app.vms);
        }

        let mut divider = 0.0;
        let columns = ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(200.0);
                ui.spacing_mut().item_spacing.y = 4.0;
                egui::ScrollArea::vertical().id_salt("template-list").max_height(320.0).show(ui, |ui| {
                    for candidate in &templates {
                        let icon = if candidate.mode == TemplateMode::Full { icons::COPY } else { icons::SLIDERS_HORIZONTAL };
                        let button = egui::Button::new(widgets::icon_text(icon, &candidate.name))
                            .selected(self.selected == candidate.name)
                            .min_size(egui::vec2(200.0, 30.0));
                        if ui.add(button).on_hover_text(candidate.mode.label()).clicked() {
                            self.selected = candidate.name.clone();
                        }
                    }
                });
            });
            divider = column_gap(ui);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&template.name).strong());
                    widgets::tag(ui, &p, template.mode.label(), if template.mode == TemplateMode::Full { p.accent } else { p.text_dim });
                });
                if !template.description.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&template.description).color(p.text_dim)).wrap());
                }
                widgets::hint(ui, &p, match template.mode {
                    TemplateMode::Config => t!("The new virtual machine gets these settings and an empty disk."),
                    TemplateMode::Full => t!("The new virtual machine is a copy of the saved one, disks included. Copying can take a few minutes."),
                });
                egui::Grid::new("from-template").num_columns(2).spacing(GRID_SPACING).show(ui, |ui| {
                    ui.label(t!("Name"));
                    ui.vertical(|ui| {
                        if ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(300.0)).changed() {
                            self.name_touched = true;
                        }
                        if !self.folder.is_empty() {
                            widgets::hint(ui, &p, &t!("In the folder {folder}", folder = self.folder));
                        }
                    });
                    ui.end_row();

                    ui.label(t!("Processors"));
                    ui.add(egui::Slider::new(&mut self.processors, 1..=self.max_processors));
                    ui.end_row();

                    ui.label(t!("Memory"));
                    ui.horizontal(|ui| {
                        widgets::size_gb(ui, &mut self.memory, 0.5..=(self.max_memory / GB).max(1) as f64);
                        ui.checkbox(&mut self.dynamic_memory, t!("Dynamic memory"));
                    });
                    ui.end_row();

                    ui.label(t!("Network"));
                    network_combo(ui, "from-template-switch", &mut self.switch_name, &usable);
                    ui.end_row();
                });
                ui.checkbox(&mut self.start, t!("Start the virtual machine once it is created"));
            });
        });
        column_line(ui, &p, divider, columns.response.rect);

        let name = self.name.trim();
        let full = folders::join(&self.folder, name);
        let problem = if name.is_empty() {
            Some(t!("Give the virtual machine a name.").to_owned())
        } else if name.contains('/') || name.contains('\\') {
            Some(t!("The name cannot contain / or \\.").to_owned())
        } else if app.vms.iter().any(|vm| vm.name.eq_ignore_ascii_case(&full)) {
            Some(t!("A virtual machine named \"{name}\" already exists.", name = full))
        } else {
            None
        };
        if let Some(problem) = &problem
            && !name.is_empty()
        {
            ui.label(RichText::new(problem).size(12.5).color(p.warn));
        }
        let (confirm, cancel) = footer(ui, &p, t!("Create"), problem.is_none(), false);
        if confirm {
            cmds.push(Cmd::Run(self.action(&template)));
        }
        if confirm || cancel { Outcome::Close } else { Outcome::Keep }
    }
}

/// A drop-down with "Not connected" and the switches that may be used.
/// Leaves room for a line between two columns of a row and gives the place
/// of that line. A plain separator would take all the height there is,
/// which in a dialog is the height of the whole window.
fn column_gap(ui: &mut Ui) -> f32 {
    ui.add_space(4.0);
    let x = ui.cursor().min.x;
    ui.add_space(8.0);
    x
}

/// Draws the line [`column_gap`] left room for, as tall as the row became.
fn column_line(ui: &Ui, p: &Palette, x: f32, row: egui::Rect) {
    ui.painter().vline(x, row.y_range(), egui::Stroke::new(1.0, p.stroke));
}

pub fn network_combo(ui: &mut Ui, id: &str, switch_name: &mut String, usable: &[VSwitch]) -> bool {
    let mut changed = false;
    let text = usable
        .iter()
        .find(|s| s.name == *switch_name)
        .map(switches::display_name)
        .unwrap_or_else(|| if switch_name.is_empty() { t!("Not connected").to_owned() } else { switch_name.clone() });
    egui::ComboBox::from_id_salt(id).width(280.0).selected_text(text).show_ui(ui, |ui| {
        if ui.selectable_label(switch_name.is_empty(), t!("Not connected")).clicked() {
            switch_name.clear();
            changed = true;
        }
        for switch in usable {
            let (kind, description) = switches::purpose(switch);
            let label = format!("{}  ·  {kind}", switches::display_name(switch));
            if ui.selectable_label(*switch_name == switch.name, label).on_hover_text(description).clicked() {
                *switch_name = switch.name.clone();
                changed = true;
            }
        }
    });
    changed
}

pub struct NewVmDialog {
    pub mode: NewVmMode,
    pub easy: EasyForm,
    pub custom: NewVmForm,
    pub from_template: FromTemplateForm,
}

impl NewVmDialog {
    /// Opens on the easy setup, or on the form with every option when the
    /// application is in advanced mode.
    pub fn new(folder: &str, host: Option<&HostInfo>, advanced: bool) -> Self {
        Self {
            mode: if advanced { NewVmMode::Custom } else { NewVmMode::Easy },
            easy: EasyForm::new(folder, host),
            custom: NewVmForm::new(folder, host),
            from_template: FromTemplateForm::new(folder, host),
        }
    }

    /// Opens ready to create a virtual machine from one template.
    pub fn from_template(folder: &str, host: Option<&HostInfo>, template: &str) -> Self {
        let mut dialog = Self::new(folder, host, false);
        dialog.mode = NewVmMode::Template;
        dialog.from_template.selected = template.to_owned();
        dialog
    }

    /// A file was chosen as the installation image.
    pub fn set_iso(&mut self, path: &str) {
        match self.mode {
            NewVmMode::Easy => self.easy.set_iso(path),
            _ => self.custom.iso = path.to_owned(),
        }
    }

    pub(super) fn show(&mut self, app: &mut App) -> Outcome {
        let p = app.palette;
        let ctx = app.ctx.clone();
        let mut cmds = Vec::new();
        let outcome = modal(&ctx, &p, "new-vm", icons::PLUS_CIRCLE, t!("New virtual machine"), 700.0, true, |ui| {
            ui.horizontal(|ui| {
                let tab = |ui: &mut Ui, mode: &mut NewVmMode, value: NewVmMode, icon: &str, label: &str, hint: &str| {
                    ui.selectable_value(mode, value, widgets::icon_text(icon, label)).on_hover_text(hint);
                };
                tab(ui, &mut self.mode, NewVmMode::Easy, icons::MAGIC_WAND, t!("Easy"), t!("Choose what to install; the rest is set up for this PC"));
                tab(ui, &mut self.mode, NewVmMode::Template, icons::STACK, t!("From a template"), t!("Start from settings or a whole virtual machine saved earlier"));
                tab(ui, &mut self.mode, NewVmMode::Custom, icons::SLIDERS_HORIZONTAL, t!("Custom"), t!("Decide every setting yourself"));
            });
            ui.separator();
            ui.add_space(2.0);
            match self.mode {
                NewVmMode::Easy => {
                    let (outcome, customise) = self.easy.body(app, ui, &mut cmds);
                    if let Some(spec) = customise {
                        self.custom.fill_from(&spec);
                        self.mode = NewVmMode::Custom;
                    }
                    outcome
                }
                NewVmMode::Template => self.from_template.body(app, ui, &mut cmds),
                NewVmMode::Custom => self.custom.body(app, ui, &mut cmds),
            }
        });
        app.cmds.extend(cmds);
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(processors: u32, memory_gb: u64) -> HostInfo {
        HostInfo {
            logical_processors: processors,
            memory_capacity: memory_gb * GB,
            culture: "fr-FR".into(),
            time_zone: "Romance Standard Time".into(),
            ..HostInfo::default()
        }
    }

    #[test]
    fn sizes_follow_the_pc_they_are_for() {
        // A large PC: Windows gets room, but not everything.
        assert_eq!(sizing(EasyOs::Windows11, 24, 64 * GB), Sizing { processors: 4, memory: 8 * GB, disk: 127 * GB });
        // A laptop with 8 GB: half of it at most.
        assert_eq!(sizing(EasyOs::Windows11, 8, 8 * GB), Sizing { processors: 4, memory: 4 * GB, disk: 127 * GB });
        // A small PC: never more processors than it has, never under 1 GB.
        let tiny = sizing(EasyOs::Windows11, 2, 4 * GB);
        assert_eq!((tiny.processors, tiny.memory), (2, 2 * GB));
        assert_eq!(sizing(EasyOs::Debian, 1, GB).processors, 1);
        assert_eq!(sizing(EasyOs::Debian, 1, GB).memory, GB);
        // Servers stay small.
        assert_eq!(sizing(EasyOs::UbuntuServer, 24, 64 * GB), Sizing { processors: 2, memory: 2 * GB, disk: 32 * GB });
        assert_eq!(sizing(EasyOs::UbuntuDesktop, 24, 64 * GB).memory, 4 * GB);
        // Nothing known about the PC: the plain defaults.
        assert_eq!(sizing(EasyOs::Windows10, 0, 0).memory, 4 * GB);
    }

    #[test]
    fn names_avoid_what_is_already_there() {
        let vms = [
            VmSummary { name: "Lab/Windows 11".into(), ..Default::default() },
            VmSummary { name: "Lab/windows 11 (2)".into(), ..Default::default() },
        ];
        assert_eq!(free_name("Windows 11", "Lab", &vms), "Windows 11 (3)");
        assert_eq!(free_name("Windows 11", "", &vms), "Windows 11");
        assert_eq!(free_name("Debian", "Lab", &vms), "Debian");
    }

    #[test]
    fn windows_11_gets_what_it_requires_without_being_asked() {
        let host = host(16, 32);
        let mut form = EasyForm::new("Lab", Some(&host));
        form.name = "Windows 11".into();
        form.set_iso(r"C:\ISO\Win11.iso");
        form.inspected = (form.iso.clone(), Some(media::identify("CCCOMA_X64FRE_EN-GB_DV9")));
        form.user = "Sam".into();
        form.password = "pw".into();
        assert_eq!(form.problem(&[]), None);
        let spec = form.spec(Some("Default Switch"));
        assert_eq!(spec.name, "Lab/Windows 11");
        assert_eq!((spec.generation, spec.processor_count, spec.memory_startup), (2, 4, 8 * GB));
        assert!(spec.secure_boot && spec.tpm && spec.dynamic_memory && spec.start_after_creation);
        assert_eq!(spec.secure_boot_template, "MicrosoftWindows");
        assert_eq!(spec.switch_name, "Default Switch");
        assert_eq!(spec.iso_path, r"C:\ISO\Win11.iso");
        let unattend = spec.unattend.unwrap();
        assert_eq!(unattend.os, UnattendOs::WindowsPro);
        assert_eq!(unattend.computer_name, "Windows-11");
        // The language of the image, the region of this PC.
        assert_eq!((unattend.media_language.as_str(), unattend.locale.as_str()), ("en-GB", "fr-FR"));

        // "No" to internet leaves it unconnected, whatever switches exist.
        form.internet = false;
        assert_eq!(form.spec(Some("Default Switch")).switch_name, "");
        form.home_edition = true;
        assert_eq!(form.spec(None).unattend.unwrap().os, UnattendOs::WindowsHome);
    }

    #[test]
    fn questions_are_only_asked_where_they_can_be_answered() {
        let host = host(8, 16);
        let mut form = EasyForm::new("", Some(&host));
        form.os = EasyOs::Debian;
        form.name = "Debian".into();
        // Debian is downloaded and installed by hand: no account questions.
        assert!(form.downloading());
        assert_eq!(form.unattend_kind(), None);
        assert_eq!(form.problem(&[]), None);
        let spec = form.spec(Some("Default Switch"));
        assert_eq!(spec.unattend, None);
        assert_eq!(spec.iso_path, "", "filled in once the download is verified");
        assert_eq!(spec.secure_boot_template, "MicrosoftUEFICertificateAuthority");
        assert!(!spec.tpm);

        // Ubuntu asks for an account, with the rules of Linux user names.
        form.os = EasyOs::UbuntuDesktop;
        assert_eq!(form.unattend_kind(), Some(UnattendKind::Ubuntu));
        form.user = "Sam".into();
        form.password = "pw".into();
        assert!(form.problem(&[]).is_some());
        form.user = "sam".into();
        assert_eq!(form.problem(&[]), None);
        assert_eq!(form.spec(None).unattend.unwrap().os, UnattendOs::Ubuntu);
        // Without the automatic setup nothing is asked and nothing is sent.
        form.automatic = false;
        form.user.clear();
        assert_eq!(form.problem(&[]), None);
        assert_eq!(form.spec(None).unattend, None);
    }

    #[test]
    fn windows_is_downloaded_as_an_evaluation_in_the_language_of_the_pc() {
        let mut pc = host(8, 16);
        pc.culture = "fr-FR".into();
        let mut form = EasyForm::new("", Some(&pc));
        // Windows 11 is what the form starts with, and it can be downloaded.
        assert!(form.downloading());
        assert_eq!(form.source().unwrap().id, "windows-11");
        assert_eq!(form.download_language(), "fr-fr");
        form.name = "W".into();
        form.user = "Sam".into();
        form.password = "pw".into();
        assert_eq!(form.problem(&[]), None);
        let spec = form.spec(None);
        assert_eq!(spec.iso_path, "", "filled in once the download is there");
        assert!(spec.tpm && spec.secure_boot);
        // An evaluation image takes no key, and Setup speaks its language.
        let unattend = spec.unattend.unwrap();
        assert_eq!(unattend.os, UnattendOs::WindowsEvaluation);
        assert_eq!(unattend.media_language, "fr-FR");
        assert_eq!(unattend.locale, "fr-FR");
        form.language = "de-de".into();
        assert_eq!(form.download_language(), "de-de");
        assert_eq!(form.spec(None).unattend.unwrap().media_language, "de-DE");
        form.os = EasyOs::Windows10;
        assert_eq!(form.source().unwrap().id, "windows-10");
        assert!(form.retired());

        // Windows Server: every major version, each with its own image.
        form.os = EasyOs::WindowsServer;
        for (index, (version, id)) in SERVER_VERSIONS.iter().enumerate() {
            form.server = index;
            assert_eq!(form.source().unwrap().id, *id);
            assert!(form.source().unwrap().title.contains(version), "{version}");
            assert_eq!(form.default_name(), format!("Windows Server {version}"));
            assert!(form.downloading());
            // It is installed by hand: no account questions.
            assert_eq!(form.unattend_kind(), None);
            assert_eq!(form.problem(&[]), None);
            assert_eq!(form.download_language(), "de-de");
        }
        assert_eq!(SERVER_VERSIONS.map(|(version, _)| version), ["2025", "2022", "2019", "2016", "2012 R2"]);
        assert!(form.retired(), "2012 R2 gets no updates any more");
        form.server = 0;
        assert!(!form.retired());
        // A language this image does not exist in gives way to the PC's.
        form.language = "ko-kr".into();
        assert_eq!(form.download_language(), "fr-fr");

        // With a file of one's own, the image says whether it takes a key.
        form.os = EasyOs::Windows11;
        form.set_iso(r"C:\ISO\Win11.iso");
        assert!(!form.downloading());
        form.inspected = (form.iso.clone(), Some(media::identify("CCCOMA_X64FRE_EN-GB_DV9")));
        assert_eq!(form.spec(None).unattend.unwrap().os, UnattendOs::WindowsPro);
        form.inspected.1 = Some(media::identify("CENA_X64FREE_EN-GB_DV9"));
        let unattend = form.spec(None).unattend.unwrap();
        assert_eq!(unattend.os, UnattendOs::WindowsEvaluation);
        assert_eq!(unattend.media_language, "en-GB");
    }

    #[test]
    fn arch_mint_and_fedora_are_downloaded_and_set_up_for_what_they_can_do() {
        let mut form = EasyForm::new("", Some(&host(8, 16)));
        form.name = "Box".into();
        for (os, id) in [(EasyOs::Mint, "mint"), (EasyOs::Fedora, "fedora"), (EasyOs::Arch, "arch")] {
            form.os = os;
            assert_eq!(form.source().unwrap().id, id);
            assert!(form.downloading());
            assert_eq!(form.unattend_kind(), None);
            assert_eq!(form.download_language(), "");
            assert_eq!(form.problem(&[]), None);
            let spec = form.spec(None);
            assert_eq!(spec.generation, 2);
            assert!(!spec.tpm);
            // Arch Linux's image cannot start with Secure Boot; the others can.
            assert_eq!(spec.secure_boot, os != EasyOs::Arch, "{id}");
            assert_eq!(spec.secure_boot_template, "MicrosoftUEFICertificateAuthority");
        }
        assert_eq!(sizing(EasyOs::Arch, 24, 64 * GB), Sizing { processors: 2, memory: 2 * GB, disk: 32 * GB });
        assert_eq!(sizing(EasyOs::Fedora, 24, 64 * GB), Sizing { processors: 4, memory: 4 * GB, disk: 64 * GB });
        assert_eq!(sizing(EasyOs::Mint, 24, 64 * GB), sizing(EasyOs::Fedora, 24, 64 * GB));
        // A file that is Arch Linux gets the same treatment.
        form.os = EasyOs::Other;
        form.set_iso(r"C:\ISO\arch.iso");
        form.inspected = (form.iso.clone(), Some(media::identify("ARCH_202612")));
        assert!(!form.spec(None).secure_boot);
        assert_eq!(EasyOs::ALL.len(), 11);
    }

    #[test]
    fn the_image_decides_what_is_set_up() {
        let mut form = EasyForm::new("", None);
        form.os = EasyOs::Other;
        form.name = "Box".into();
        assert!(form.problem(&[]).unwrap().contains("installation image"));
        form.set_iso(r"C:\ISO\thing.iso");
        // Not recognised: no Secure Boot, no questions.
        form.inspected = (form.iso.clone(), Some(media::identify("MY_DISC")));
        assert_eq!(form.unattend_kind(), None);
        assert!(!form.spec(None).secure_boot);
        // Recognised as Ubuntu although "Something else" was chosen.
        form.inspected.1 = Some(media::identify("Ubuntu 26.04.1 LTS amd64"));
        assert_eq!(form.unattend_kind(), Some(UnattendKind::Ubuntu));
        assert!(form.spec(None).secure_boot);
        // An ARM image is refused.
        form.inspected.1 = Some(media::identify("CCCOMA_A64FRE_EN-US_DV9"));
        assert!(form.problem(&[]).unwrap().contains("ARM"));
    }

    #[test]
    fn a_template_fills_the_form_and_becomes_the_right_request() {
        let host = host(8, 16);
        let mut form = FromTemplateForm::new("Lab", Some(&host));
        let mut template = Template {
            name: "Agent".into(),
            mode: TemplateMode::Config,
            spec: NewVmSpec { processor_count: 32, memory_startup: 64 * GB, switch_name: "Gone".into(), ..Default::default() },
            ..Default::default()
        };
        let lab = VSwitch { name: "Lab net".into(), ..Default::default() };
        form.fill(&template, &[&lab]);
        // No more than this PC has, and no switch that is not there.
        assert_eq!((form.processors, form.memory), (8, 16 * GB));
        assert_eq!(form.switch_name, "");
        form.name = "Agent 7".into();
        form.switch_name = "Lab net".into();
        let Action::CreateVm(spec) = form.action(&template) else { panic!() };
        assert_eq!((spec.name.as_str(), spec.processor_count, spec.switch_name.as_str()), ("Lab/Agent 7", 8, "Lab net"));

        template.mode = TemplateMode::Full;
        template.path = r"D:\Templates\Agent".into();
        let Action::CreateFromTemplate { template_path, spec, .. } = form.action(&template) else { panic!() };
        assert_eq!(template_path, r"D:\Templates\Agent");
        assert_eq!(spec.name, "Lab/Agent 7");
    }
}
