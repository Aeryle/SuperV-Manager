//! Application state and the top-level frame layout.
//!
//! The UI thread never blocks on Hyper-V: queries and actions run on worker
//! threads and report back through a channel that is drained every frame.

mod console_view;
mod dialogs;
mod folder_view;
mod shots;
mod sidebar;
pub mod theme;
mod toasts;
mod vm_tabs;
mod vm_view;
mod widgets;

use crate::backend::{Action, Backend, Progress};
use crate::folders;
use crate::model::*;
use dialogs::Dialog;
use eframe::egui::{self, Align, Color32, Frame, Layout, Margin, RichText, Ui};
use egui_phosphor::regular as icons;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use theme::Palette;
pub use toasts::ToastKind;
use vm_view::{VmTab, VmView};

/// Number of CPU samples kept per VM (one every two seconds).
pub const HISTORY_LEN: usize = 60;
const POLL_INTERVAL: Duration = Duration::from_secs(2);
const DETAILS_INTERVAL: Duration = Duration::from_secs(4);
const THUMBNAIL_INTERVAL: Duration = Duration::from_millis(2500);

/// Startup options from the command line.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub demo: bool,
    /// Shown as a banner when demo mode was not asked for explicitly.
    pub demo_reason: Option<String>,
    pub light: bool,
    /// Render each named view to a PNG in this directory, then exit.
    pub screenshots: Option<std::path::PathBuf>,
    /// Start that tour at the first view whose name starts with this.
    pub screenshots_from: Option<String>,
    /// Use this language instead of the one in the settings.
    pub language: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    /// A folder path; the empty string is the top level.
    Folder(String),
    Vm(String),
}

/// Preferences stored next to the user's profile.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub dark: bool,
    /// Reveals advanced features such as GPU acceleration.
    pub advanced: bool,
    /// Folders that exist without containing a VM yet.
    pub extra_folders: Vec<String>,
    pub collapsed_folders: Vec<String>,
    pub guest_destination: String,
    pub console: console_view::ConsoleSettings,
    /// The language of the interface, as the code of a language file
    /// ("fr"). Empty follows the language of Windows.
    pub language: String,
    /// Where downloaded installation images are kept. Empty for a folder
    /// next to Hyper-V's virtual hard disks.
    pub images_folder: String,
    /// Where the copies of full templates are kept. Empty for a folder
    /// next to Hyper-V's virtual machines.
    pub templates_folder: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            dark: true,
            advanced: false,
            extra_folders: Vec::new(),
            collapsed_folders: Vec::new(),
            guest_destination: "C:\\Users\\Public\\Desktop".into(),
            console: console_view::ConsoleSettings::default(),
            language: String::new(),
            images_folder: String::new(),
            templates_folder: String::new(),
        }
    }
}

impl Settings {
    /// The folder the settings, templates and translations are kept in.
    pub fn dir() -> Option<std::path::PathBuf> {
        let base = if cfg!(windows) {
            std::env::var_os("APPDATA").map(std::path::PathBuf::from)?
        } else {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(std::path::PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
                })?
        };
        Some(base.join("Super-V Manager"))
    }

    fn path() -> Option<std::path::PathBuf> {
        Some(Self::dir()?.join("settings.json"))
    }

    /// Where language files are looked for: next to the program, then in
    /// the settings folder (which wins).
    pub fn language_dirs() -> Vec<std::path::PathBuf> {
        let beside = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("lang")));
        beside.into_iter().chain(Self::dir().map(|dir| dir.join("lang"))).collect()
    }

    fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, text);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TaskState {
    Running,
    Done,
    Failed(String),
}

pub struct Task {
    pub id: u64,
    pub title: String,
    pub action: Action,
    pub state: TaskState,
    pub progress: Option<Progress>,
    pub started: Instant,
    pub finished: Option<Instant>,
    /// What a finished task found out and is worth reading later, such as
    /// who signed a downloaded image.
    pub note: Option<String>,
}

/// Which field or operation a native file dialog was opened for.
#[derive(Clone, Debug, PartialEq)]
pub enum PickTarget {
    NewVmIso,
    NewVmDisk,
    NewVmLocation,
    /// The folder the copy of a full template is saved in.
    TemplateFolder,
    AttachDisk(String),
    InsertIso(String, DriveSlot),
    ImportPath,
    ExportDestination,
    CheckpointExportDestination,
    DiskOpen,
    DiskNewPath,
    DiskParent,
    DiskConvertDestination,
    HostVmPath,
    HostVhdPath,
    SendFiles,
    GuestUpload,
    GuestDownload(Vec<String>),
}

#[derive(Clone, Debug)]
pub enum PickKind {
    File(&'static str, &'static [&'static str]),
    Files,
    Folder,
    Save(String, &'static str, &'static [&'static str]),
}

pub const VHD_EXTENSIONS: &[&str] = &["vhdx", "vhd"];
pub const ISO_EXTENSIONS: &[&str] = &["iso"];

/// Something the UI wants done once the current frame has been drawn.
pub enum Cmd {
    Run(Action),
    /// Show the integrated console of a VM.
    Console(String),
    Select(Selection),
    Dialog(Dialog),
    Pick(PickTarget, PickKind),
    ToggleFolder(String),
    Refresh,
    GuestNavigate(String),
    SaveSettings,
    /// Download and verify the image `source` from the catalog, then
    /// create the virtual machine with it as its installation disc.
    Install { spec: NewVmSpec, source: String, language: String },
    /// Keep a configuration template.
    SaveTemplate(crate::templates::Template),
    /// Copy a virtual machine into a full template. The template is kept
    /// once the copy has been made.
    CaptureTemplate { id: String, name: String, template: crate::templates::Template, replace: bool },
    DeleteTemplate(String),
    /// Change a template's name and description: (old name, new name, description).
    DescribeTemplate(String, String, String),
    SetLanguage(String),
    ReloadLanguages,
    /// Opens the folder language files are put in, with a template in it.
    OpenLanguageFolder,
    SetAdvanced(bool),
    /// Opens "New virtual machine" for a folder.
    NewVm(String),
    /// Asks a running task to stop, if it can be stopped.
    CancelTask(u64),
}

enum Msg {
    Host(crate::backend::Result<HostInfo>),
    Vms(crate::backend::Result<Vec<VmSummary>>),
    Details(String, crate::backend::Result<VmDetails>),
    Thumbnail(String, crate::backend::Result<Option<Thumbnail>>),
    Switches(crate::backend::Result<Vec<VSwitch>>),
    NetAdapters(crate::backend::Result<Vec<HostNetAdapter>>),
    HostGpus(crate::backend::Result<Vec<HostGpu>>),
    VhdInfo(String, crate::backend::Result<VhdInfo>),
    GuestListing(String, crate::backend::Result<GuestListing>),
    TaskProgress(u64, Progress),
    TaskDone(u64, crate::backend::Result<Value>),
    Picked(PickTarget, Vec<String>),
}

/// Lets the UI wake the polling thread for an immediate refresh.
#[derive(Default)]
struct Wake {
    flag: Mutex<bool>,
    cond: Condvar,
}

impl Wake {
    fn notify(&self) {
        *self.flag.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.cond.notify_all();
    }

    fn wait(&self, timeout: Duration) {
        let guard = self.flag.lock().unwrap_or_else(|e| e.into_inner());
        let (mut guard, _) = self
            .cond
            .wait_timeout_while(guard, timeout, |woken| !*woken)
            .unwrap_or_else(|e| e.into_inner());
        *guard = false;
    }
}

/// An editable copy of a setting that follows the live value until the user
/// changes it.
#[derive(Clone, Debug, Default)]
pub struct Draft<T> {
    base: Option<T>,
    pub value: T,
}

impl<T: Clone + PartialEq> Draft<T> {
    pub fn sync(&mut self, current: &T) {
        let untouched = self.base.as_ref().is_none_or(|base| *base == self.value);
        if untouched {
            self.value = current.clone();
        }
        self.base = Some(current.clone());
    }

    pub fn dirty(&self) -> bool {
        self.base.as_ref().is_some_and(|base| *base != self.value)
    }

    pub fn revert(&mut self) {
        if let Some(base) = &self.base {
            self.value = base.clone();
        }
    }
}

pub struct App {
    backend: Arc<dyn Backend>,
    ctx: egui::Context,
    options: Options,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    wake: Arc<Wake>,
    pub settings: Settings,
    pub palette: Palette,

    pub host: Option<HostInfo>,
    pub vms: Vec<VmSummary>,
    pub vms_loaded: bool,
    pub history: HashMap<String, VecDeque<f32>>,
    pub switches: Vec<VSwitch>,
    pub net_adapters: Vec<HostNetAdapter>,
    pub host_gpus: Option<Result<Vec<HostGpu>, String>>,
    gpus_inflight: bool,
    /// Volumes of virtual disks mounted on the host, by lowercased path.
    pub mounts: HashMap<String, Vec<MountedVolume>>,
    pub vhd_cache: HashMap<String, Result<VhdInfo, String>>,
    /// `(lowercased disk path, vm id)`: disks to attach once created.
    pub attach_after_create: Vec<(String, String)>,
    /// `(task, machine)`: virtual machines to create once the download of
    /// their installation image has finished and been verified.
    after_fetch: Vec<(u64, NewVmSpec)>,
    /// `(task, template)`: full templates to keep once their copy exists.
    after_capture: Vec<(u64, crate::templates::Template)>,
    pub templates: crate::templates::Store,
    pub languages: Vec<crate::i18n::Language>,
    /// The language in use ("en", "fr", …).
    pub language: String,

    pub selection: Selection,
    pub search: String,
    pub vm_view: VmView,
    pub console: console_view::ConsoleView,

    pub tasks: Vec<Task>,
    next_task: u64,
    pub show_activity: bool,
    pub toasts: toasts::Toasts,
    pub dialog: Option<Dialog>,
    cmds: Vec<Cmd>,
    shots: Option<shots::ShotRunner>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, backend: Arc<dyn Backend>, options: Options) -> Self {
        let ctx = cc.egui_ctx.clone();
        // Demo sessions and screenshot tours never read or write the real
        // preferences.
        let mut settings = if options.demo || options.screenshots.is_some() { Settings::default() } else { Settings::load() };
        if options.light {
            settings.dark = false;
        }
        theme::install_fonts(&ctx);
        theme::apply(&ctx, settings.dark);

        // A tour is always in English, so that its pictures compare.
        let touring = options.screenshots.is_some();
        let language_dirs = Settings::language_dirs();
        let (languages, _) = crate::i18n::available(&language_dirs);
        let wanted = match &options.language {
            Some(code) => code.clone(),
            None if touring => "en".to_owned(),
            None => settings.language.clone(),
        };
        let language = crate::i18n::resolve(&wanted, &crate::i18n::system_languages(), &languages);
        crate::i18n::activate(&language, &language_dirs);

        let templates = if options.demo || touring {
            crate::templates::Store::demo()
        } else {
            crate::templates::Store::load(Settings::dir().map(|dir| dir.join("templates")))
        };

        // The console reads its keys and sets its pointer at the window
        // itself. Without that it falls back to what the UI toolkit offers.
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
            if let Ok(handle) = cc.window_handle()
                && let RawWindowHandle::Win32(window) = handle.as_raw()
            {
                crate::console::window::attach(window.hwnd.get());
            }
        }

        let (tx, rx) = channel();
        let wake = Arc::new(Wake::default());
        spawn_poller(backend.clone(), tx.clone(), ctx.clone(), wake.clone());

        let shots = options.screenshots.clone().map(|dir| shots::ShotRunner::new(dir, options.screenshots_from.as_deref()));
        let mut app = Self {
            backend,
            ctx,
            tx,
            rx,
            wake,
            palette: Palette::new(settings.dark),
            settings,
            host: None,
            vms: Vec::new(),
            vms_loaded: false,
            history: HashMap::new(),
            switches: Vec::new(),
            net_adapters: Vec::new(),
            host_gpus: None,
            gpus_inflight: false,
            mounts: HashMap::new(),
            vhd_cache: HashMap::new(),
            attach_after_create: Vec::new(),
            after_fetch: Vec::new(),
            after_capture: Vec::new(),
            templates,
            languages,
            language,
            selection: Selection::Folder(String::new()),
            search: String::new(),
            vm_view: VmView::default(),
            console: console_view::ConsoleView::default(),
            tasks: Vec::new(),
            next_task: 1,
            show_activity: false,
            toasts: toasts::Toasts::default(),
            dialog: None,
            cmds: Vec::new(),
            shots,
            options,
        };
        app.refresh_switches();
        app
    }

    // -- background work ----------------------------------------------------

    /// Runs `job` on a worker thread and delivers its message to the UI.
    fn spawn(&self, job: impl FnOnce(&dyn Backend) -> Msg + Send + 'static) {
        let backend = self.backend.clone();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let msg = job(backend.as_ref());
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    /// Starts an action in the background and returns the number of its
    /// entry in the activity list.
    pub fn run(&mut self, action: Action) -> u64 {
        let id = self.next_task;
        self.next_task += 1;
        self.tasks.push(Task {
            id,
            title: action.title(),
            action: action.clone(),
            state: TaskState::Running,
            progress: None,
            started: Instant::now(),
            finished: None,
            note: None,
        });
        // Keep the list bounded: drop the oldest finished entries.
        while self.tasks.len() > 60 {
            match self.tasks.iter().position(|t| t.state != TaskState::Running) {
                Some(i) => drop(self.tasks.remove(i)),
                None => break,
            }
        }
        let backend = self.backend.clone();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let mut report = |progress: Progress| {
                let _ = tx.send(Msg::TaskProgress(id, progress));
                ctx.request_repaint();
            };
            let result = backend.execute(&action, &mut report);
            let _ = tx.send(Msg::TaskDone(id, result));
            ctx.request_repaint();
        });
        id
    }

    /// The folder downloaded installation images are kept in.
    pub fn images_folder(&self) -> String {
        if !self.settings.images_folder.trim().is_empty() {
            return self.settings.images_folder.trim().to_owned();
        }
        let disks = self.host.as_ref().map(|h| h.default_vhd_path.trim_end_matches(['\\', '/'])).unwrap_or_default();
        if disks.is_empty() {
            r"C:\ProgramData\Super-V Manager\Images".to_owned()
        } else {
            crate::util::join_path(disks, "Installation images")
        }
    }

    /// The folder the copies of full templates are kept in.
    pub fn templates_folder(&self) -> String {
        if !self.settings.templates_folder.trim().is_empty() {
            return self.settings.templates_folder.trim().to_owned();
        }
        let machines = self.host.as_ref().map(|h| h.default_vm_path.trim_end_matches(['\\', '/'])).unwrap_or_default();
        if machines.is_empty() {
            r"C:\ProgramData\Super-V Manager\Templates".to_owned()
        } else {
            crate::util::join_path(machines, "Templates")
        }
    }

    /// The switches a virtual machine in `folder` may use: those for
    /// everyone, and those of `folder` and the folders above it.
    pub fn switches_for(&self, folder: &str) -> Vec<&VSwitch> {
        self.switches.iter().filter(|switch| switch.usable_in(folder)).collect()
    }

    /// The switch that gives a new virtual machine internet access: the
    /// one Windows provides, or else the first that reaches a network.
    pub fn internet_switch(&self, folder: &str) -> Option<&VSwitch> {
        let usable = self.switches_for(folder);
        usable
            .iter()
            .find(|s| s.is_default())
            .or_else(|| usable.iter().find(|s| s.kind == SwitchKind::External))
            .copied()
    }

    pub fn set_language(&mut self, code: &str) {
        let dirs = Settings::language_dirs();
        self.languages = crate::i18n::available(&dirs).0;
        self.language = crate::i18n::resolve(code, &crate::i18n::system_languages(), &self.languages);
        crate::i18n::activate(&self.language, &dirs);
    }

    pub fn refresh(&mut self) {
        self.wake.notify();
        self.vm_view.details_stale = true;
    }

    pub fn refresh_switches(&mut self) {
        self.spawn(|b| Msg::Switches(b.switches()));
    }

    pub fn refresh_net_adapters(&mut self) {
        self.spawn(|b| Msg::NetAdapters(b.net_adapters()));
    }

    pub fn request_host_gpus(&mut self, force: bool) {
        if self.gpus_inflight || (self.host_gpus.is_some() && !force) {
            return;
        }
        self.gpus_inflight = true;
        self.spawn(|b| Msg::HostGpus(b.host_gpus()));
    }

    pub fn request_vhd_info(&mut self, path: &str) {
        let path = path.to_owned();
        self.vhd_cache.remove(&path.to_lowercase());
        self.spawn(move |b| {
            let info = b.vhd_info(&path);
            Msg::VhdInfo(path, info)
        });
    }

    pub fn request_guest_listing(&mut self, path: String) {
        let Selection::Vm(id) = &self.selection else { return };
        let id = id.clone();
        let cred = self.vm_view.files.cred.clone();
        self.vm_view.files.loading = true;
        self.vm_view.files.error = None;
        self.spawn(move |b| {
            let listing = b.guest_list(&id, &cred, &path);
            Msg::GuestListing(id, listing)
        });
    }

    fn pick(&mut self, target: PickTarget, kind: PickKind) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let dialog = rfd::FileDialog::new();
            let picked: Vec<std::path::PathBuf> = match kind {
                PickKind::File(name, extensions) => dialog
                    .add_filter(name, extensions)
                    .pick_file()
                    .into_iter()
                    .collect(),
                PickKind::Files => dialog.pick_files().unwrap_or_default(),
                PickKind::Folder => dialog.pick_folder().into_iter().collect(),
                PickKind::Save(file_name, name, extensions) => dialog
                    .set_file_name(file_name)
                    .add_filter(name, extensions)
                    .save_file()
                    .into_iter()
                    .collect(),
            };
            if !picked.is_empty() {
                let paths = picked
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                let _ = tx.send(Msg::Picked(target, paths));
                ctx.request_repaint();
            }
        });
    }

    // -- lookups ------------------------------------------------------------

    pub fn vm(&self, id: &str) -> Option<&VmSummary> {
        self.vms.iter().find(|v| v.id == id)
    }

    pub fn selected_vm(&self) -> Option<&VmSummary> {
        match &self.selection {
            Selection::Vm(id) => self.vm(id),
            Selection::Folder(_) => None,
        }
    }

    /// A task is currently running against this VM.
    pub fn vm_busy(&self, id: &str) -> bool {
        self.tasks
            .iter()
            .any(|t| t.state == TaskState::Running && t.action.vm_id() == Some(id) && !t.action.is_quiet())
    }

    pub fn running_tasks(&self) -> usize {
        self.tasks.iter().filter(|t| t.state == TaskState::Running).count()
    }

    pub fn folder_tree(&self) -> folders::Folder {
        folders::Folder::build(
            self.vms.iter().map(|v| v.name.as_str()),
            self.settings.extra_folders.iter().map(String::as_str),
        )
    }

    pub fn toast(&mut self, kind: ToastKind, text: impl Into<String>) {
        self.toasts.push(kind, text);
    }

    /// Keeps what a task found out with the task, for the Activity list.
    fn note(&mut self, task: u64, text: &str) {
        if let Some(task) = self.tasks.iter_mut().find(|t| t.id == task) {
            task.note = Some(text.to_owned());
        }
    }

    pub fn select(&mut self, selection: Selection) {
        if self.selection != selection {
            if let Selection::Vm(id) = &selection {
                self.vm_view.reset_for(id);
            }
            self.selection = selection;
        }
    }

    // -- message handling ---------------------------------------------------

    fn pump(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            self.handle(msg);
        }
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Host(Ok(host)) => self.host = Some(host),
            Msg::Host(Err(e)) => {
                self.host = Some(HostInfo {
                    error: e.message,
                    ..self.host.clone().unwrap_or_default()
                });
            }
            Msg::Vms(Ok(mut vms)) => {
                vms.sort_by_key(|v| v.name.to_lowercase());
                for vm in &vms {
                    let samples = self.history.entry(vm.id.clone()).or_default();
                    samples.push_back(vm.cpu_usage as f32);
                    while samples.len() > HISTORY_LEN {
                        samples.pop_front();
                    }
                }
                self.history.retain(|id, _| vms.iter().any(|v| v.id == *id));
                // A selected VM that vanished (deleted elsewhere) falls back
                // to the folder it was in.
                if let Selection::Vm(id) = &self.selection
                    && self.vms_loaded
                    && !vms.iter().any(|v| v.id == *id)
                {
                    let folder = self
                        .vm(id)
                        .map(|v| folders::folder_of(&v.name))
                        .unwrap_or_default();
                    self.selection = Selection::Folder(folder);
                }
                self.vms = vms;
                self.vms_loaded = true;
            }
            Msg::Vms(Err(_)) => {
                // The reason is reported through the host information.
                self.vms_loaded = true;
            }
            Msg::Details(id, result) => {
                if self.vm_view.id == id {
                    self.vm_view.details_inflight = false;
                    self.vm_view.details_at = Some(Instant::now());
                    match result {
                        Ok(details) => self.vm_view.set_details(details),
                        Err(e) => self.vm_view.details_error = Some(e.message),
                    }
                }
            }
            Msg::Thumbnail(id, result) => {
                if self.vm_view.id == id {
                    self.vm_view.thumb_inflight = false;
                    self.vm_view.thumb_at = Some(Instant::now());
                    match result {
                        Ok(Some(t)) if t.rgba.len() == (t.width * t.height * 4) as usize => {
                            let image = egui::ColorImage::from_rgba_unmultiplied(
                                [t.width as usize, t.height as usize],
                                &t.rgba,
                            );
                            self.vm_view.thumbnail = Some(self.ctx.load_texture(
                                "vm-thumbnail",
                                image,
                                egui::TextureOptions::LINEAR,
                            ));
                            self.vm_view.thumb_error = None;
                        }
                        Ok(_) => {
                            self.vm_view.thumbnail = None;
                            self.vm_view.thumb_error = None;
                        }
                        // The last good picture stays; the reason is shown
                        // when there is none.
                        Err(e) => self.vm_view.thumb_error = Some(e.message),
                    }
                }
            }
            Msg::Switches(Ok(switches)) => self.switches = switches,
            Msg::Switches(Err(_)) => {}
            Msg::NetAdapters(Ok(adapters)) => self.net_adapters = adapters,
            Msg::NetAdapters(Err(_)) => {}
            Msg::HostGpus(result) => {
                self.gpus_inflight = false;
                self.host_gpus = Some(result.map_err(|e| e.message));
            }
            Msg::VhdInfo(path, result) => {
                self.vhd_cache
                    .insert(path.to_lowercase(), result.map_err(|e| e.message));
            }
            Msg::GuestListing(id, result) => {
                if self.vm_view.id == id {
                    let files = &mut self.vm_view.files;
                    files.loading = false;
                    match result {
                        Ok(listing) => {
                            files.path_input = listing.path.clone();
                            files.listing = Some(listing);
                            files.selected.clear();
                            files.connected = true;
                            files.error = None;
                        }
                        Err(e) => files.error = Some(e.message),
                    }
                }
            }
            Msg::TaskProgress(id, progress) => {
                if let Some(task) = self.tasks.iter_mut().find(|t| t.id == id) {
                    task.progress = Some(progress);
                }
            }
            Msg::TaskDone(id, result) => self.task_done(id, result),
            Msg::Picked(target, paths) => self.picked(target, paths),
        }
    }

    fn task_done(&mut self, id: u64, result: crate::backend::Result<Value>) {
        let Some(task) = self.tasks.iter_mut().find(|t| t.id == id) else { return };
        task.finished = Some(Instant::now());
        let action = task.action.clone();
        let title = task.title.clone();
        match &result {
            Ok(_) => task.state = TaskState::Done,
            Err(e) => task.state = TaskState::Failed(e.message.clone()),
        }
        // The password of an unattended setup has done its job.
        if let Action::CreateVm(spec) = &mut task.action
            && let Some(unattend) = &mut spec.unattend
        {
            unattend.password.clear();
        }
        self.refresh();

        // A virtual machine that was waiting for its installation image is
        // created now, with the verified file as its disc.
        if let Some(index) = self.after_fetch.iter().position(|(task, _)| *task == id) {
            let (_, mut spec) = self.after_fetch.remove(index);
            if let Ok(value) = &result
                && let Some(path) = value["path"].as_str()
            {
                spec.iso_path = path.to_owned();
                self.run(Action::CreateVm(spec));
            }
        }
        // A full template is only kept once its copy exists.
        if let Some(index) = self.after_capture.iter().position(|(task, _)| *task == id) {
            let (_, mut template) = self.after_capture.remove(index);
            if let Ok(value) = &result {
                template.size = value["size"].as_u64().unwrap_or(0);
                if let Err(e) = self.templates.save(template) {
                    self.toast(ToastKind::Error, e);
                }
            }
        }

        // A disk created for a VM is attached to it as soon as it exists.
        if let Action::CreateVhd { path, .. } = &action {
            let key = path.to_lowercase();
            if let Some(index) = self.attach_after_create.iter().position(|(p, _)| *p == key) {
                let (_, vm_id) = self.attach_after_create.remove(index);
                if result.is_ok() {
                    self.run(Action::AddDisk { id: vm_id, path: path.clone() });
                }
            }
        }
        let value = match result {
            Ok(value) => value,
            Err(e) if e.message == crate::fetch::CANCELLED => {
                let text = match &action {
                    Action::CheckImage { .. } => t!("{title}: cancelled.", title = title),
                    _ => t!("{title}: cancelled. What was downloaded so far is kept for next time.", title = title),
                };
                self.toast(ToastKind::Info, text);
                return;
            }
            Err(e) => {
                self.toast(ToastKind::Error, t!("{title} failed\n{reason}", title = title, reason = e.message));
                return;
            }
        };
        let strings = |key: &str| -> Vec<String> {
            value[key]
                .as_array()
                .map(|items| items.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
                .unwrap_or_default()
        };
        let mut message = t!("{title}: done", title = title);
        match &action {
            Action::CreateVm(_) | Action::ImportVm { .. } | Action::CreateFromTemplate { .. } => {
                if let Some(new_id) = value["id"].as_str() {
                    self.select(Selection::Vm(new_id.to_owned()));
                }
                for note in strings("notes") {
                    self.toast(ToastKind::Info, note);
                }
                if let Action::CreateVm(spec) = &action
                    && let Some(unattend) = &spec.unattend
                {
                    message = if !spec.start_after_creation {
                        t!("{title}: done. Start it to begin the installation; a Windows disc asks for a key press first.", title = title)
                    } else if unattend.os == UnattendOs::Ubuntu {
                        t!("{title}: done. The installer starts on its own; confirm once when it asks whether to continue.", title = title)
                    } else {
                        t!("{title}: done. Windows now installs itself; this takes a while.", title = title)
                    };
                }
            }
            Action::FetchImage { .. } => {
                let file = value["file_name"].as_str().unwrap_or_default();
                let signer = value["signer"].as_str().unwrap_or_default();
                let fingerprint = crate::fetch::verify::spaced(value["fingerprint"].as_str().unwrap_or_default());
                let reused = value["reused"].as_bool().unwrap_or(false);
                message = if value["vouched"].as_str() == Some("microsoft") {
                    // Said as it is: where it came from, not that it is proven.
                    let host = value["host"].as_str().unwrap_or_default();
                    let sha256 = crate::fetch::verify::spaced(value["sha256"].as_str().unwrap_or_default());
                    if reused {
                        t!("{file} was already here, unchanged since it was downloaded from Microsoft.\nSHA-256: {sha256}", file = file, sha256 = sha256)
                    } else {
                        t!("{file} was downloaded from Microsoft ({host}). Microsoft publishes no signature to check it against.\nSHA-256: {sha256}", file = file, host = host, sha256 = sha256)
                    }
                } else if reused {
                    t!("{file} was already here and is genuine.\nSigned by {signer}\n{fingerprint}", file = file, signer = signer, fingerprint = fingerprint)
                } else {
                    t!("{file} was downloaded and is genuine.\nSigned by {signer}\n{fingerprint}", file = file, signer = signer, fingerprint = fingerprint)
                };
                // The toast is gone in a moment; this stays under Activity.
                self.note(id, &message);
            }
            Action::CheckImage { .. } => {
                let file = value["file_name"].as_str().unwrap_or_default();
                let sha256 = crate::fetch::verify::spaced(value["sha256"].as_str().unwrap_or_default());
                if value["matched"].as_bool().unwrap_or(false) {
                    message = t!(
                        "{file} is genuine: its SHA-256 is the one Microsoft publishes for {product}, {edition}.\nSHA-256: {sha256}",
                        file = file,
                        product = value["product"].as_str().unwrap_or_default(),
                        edition = value["edition"].as_str().unwrap_or_default(),
                        sha256 = sha256
                    );
                    self.note(id, &message);
                } else {
                    // Not a success, and not proof of anything by itself.
                    let text = t!(
                        "{file} matches none of the {count} checksums Microsoft publishes today for Windows 11 and Windows 10. That is to be expected of an older release, an evaluation image or an image made with the Media Creation Tool. For an image just downloaded from Microsoft's page, it means the file is damaged or was altered.\nSHA-256: {sha256}",
                        file = file,
                        count = value["published"].as_u64().unwrap_or(0),
                        sha256 = sha256
                    );
                    self.note(id, &text);
                    self.toast(ToastKind::Info, text);
                    return;
                }
            }
            Action::RenameVm { .. } | Action::RenameMany { .. } => {
                let cut = strings("disconnected");
                if !cut.is_empty() {
                    self.toast(
                        ToastKind::Info,
                        t!("Disconnected from {switches}: that belongs to a folder the virtual machine is no longer in.", switches = cut.join(", ")),
                    );
                }
                self.refresh_switches();
            }
            // Without a name, only a copy that is no longer needed was deleted.
            Action::DeleteTemplate { template, .. } if !template.is_empty() => {
                if let Err(e) = self.templates.remove(template) {
                    self.toast(ToastKind::Error, e);
                }
            }
            Action::DeleteVm { id, name, .. } => {
                if self.selection == Selection::Vm(id.clone()) {
                    self.selection = Selection::Folder(folders::folder_of(name));
                }
                let left = strings("not_deleted");
                if !left.is_empty() {
                    self.toast(
                        ToastKind::Error,
                        t!("These files are still in use and were not deleted:\n{files}", files = left.join("\n")),
                    );
                }
            }
            Action::ExportVm { .. } | Action::ExportCheckpoint { .. } => {
                if let Some(path) = value["path"].as_str() {
                    message = t!("{title}: saved to {path}", title = title, path = path);
                }
            }
            Action::MountVhd { path, .. } => {
                let volumes: Vec<MountedVolume> =
                    serde_json::from_value(value["volumes"].clone()).unwrap_or_default();
                message = if volumes.is_empty() {
                    t!("{title}: mounted, but no readable volume was found", title = title)
                } else {
                    let roots: Vec<&str> = volumes.iter().map(|v| v.root.as_str()).collect();
                    t!("{title}: available at {roots}", title = title, roots = roots.join(", "))
                };
                self.mounts.insert(path.to_lowercase(), volumes);
            }
            Action::DismountVhd { path } => {
                self.mounts.remove(&path.to_lowercase());
            }
            Action::CreateSwitch { .. }
            | Action::RemoveSwitch { .. }
            | Action::RenameSwitch { .. }
            | Action::SetSwitchNotes { .. }
            | Action::ResetSwitches { .. } => {
                let cut = strings("disconnected_vms");
                if !cut.is_empty() {
                    self.toast(
                        ToastKind::Info,
                        t!("Disconnected from the switch, which now belongs to a folder they are not in: {machines}", machines = cut.join(", ")),
                    );
                }
                self.refresh_switches();
            }
            Action::CreateVhd { path, .. }
            | Action::ResizeVhd { path, .. }
            | Action::CompactVhd { path }
            | Action::MergeVhd { path } => {
                if let Some(Dialog::Disks(form)) = &self.dialog
                    && form.path.eq_ignore_ascii_case(path)
                {
                    self.request_vhd_info(&path.clone());
                }
            }
            Action::GuestUpload { .. } | Action::GuestDelete { .. } | Action::GuestMkdir { .. } => {
                let path = self.vm_view.files.path_input.clone();
                self.request_guest_listing(path);
            }
            Action::EnableGpu { .. } => {
                let mut lines = vec!["GPU acceleration is enabled.".to_owned()];
                if let Some(driver) = value["driver"].as_str().filter(|d| !d.is_empty()) {
                    lines.push(t!("Installed driver: {driver}", driver = driver));
                }
                lines.extend(strings("changes"));
                message = lines.join("\n");
            }
            Action::UpdateGpuDrivers { .. } => {
                if let Some(driver) = value["driver"].as_str().filter(|d| !d.is_empty()) {
                    message = t!("Guest GPU driver is now {driver}", driver = driver);
                }
            }
            Action::RestartElevated => {
                // The elevated instance is starting; this one steps aside.
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            _ => {}
        }
        if !action.is_quiet() {
            self.toast(ToastKind::Success, message);
        }
    }

    fn picked(&mut self, target: PickTarget, mut paths: Vec<String>) {
        let first = paths.first().cloned().unwrap_or_default();
        match target {
            PickTarget::AttachDisk(id) => {
                self.run(Action::AddDisk { id, path: first });
            }
            PickTarget::InsertIso(id, slot) => {
                self.run(Action::SetDvdMedia { id, slot, path: first });
            }
            PickTarget::SendFiles => {
                self.vm_view.files.send_queue.append(&mut paths);
                self.vm_view.files.send_queue.dedup();
            }
            PickTarget::GuestUpload => {
                if let Selection::Vm(id) = &self.selection {
                    let action = Action::GuestUpload {
                        id: id.clone(),
                        cred: self.vm_view.files.cred.clone(),
                        sources: paths,
                        destination: self.vm_view.files.path_input.clone(),
                    };
                    self.run(action);
                }
            }
            PickTarget::GuestDownload(sources) => {
                if let Selection::Vm(id) = &self.selection {
                    let action = Action::GuestDownload {
                        id: id.clone(),
                        cred: self.vm_view.files.cred.clone(),
                        sources,
                        destination: first,
                    };
                    self.run(action);
                }
            }
            other => {
                if let Some(dialog) = &mut self.dialog {
                    dialog.picked(&other, &first);
                    if other == PickTarget::DiskOpen {
                        self.request_vhd_info(&first);
                    }
                }
            }
        }
    }

    fn apply_cmds(&mut self) {
        for cmd in std::mem::take(&mut self.cmds) {
            match cmd {
                Cmd::Run(action) => {
                    // Its result is something to read: show where it appears.
                    if matches!(action, Action::CheckImage { .. }) {
                        self.show_activity = true;
                    }
                    self.run(action);
                }
                Cmd::Console(id) => self.show_console(&id),
                Cmd::Select(selection) => self.select(selection),
                Cmd::Dialog(dialog) => self.open_dialog(dialog),
                Cmd::Pick(target, kind) => self.pick(target, kind),
                Cmd::ToggleFolder(path) => {
                    let collapsed = &mut self.settings.collapsed_folders;
                    match collapsed.iter().position(|p| *p == path) {
                        Some(i) => drop(collapsed.remove(i)),
                        None => collapsed.push(path),
                    }
                    self.save_settings();
                }
                Cmd::Refresh => {
                    self.refresh();
                    self.refresh_switches();
                }
                Cmd::GuestNavigate(path) => self.request_guest_listing(path),
                Cmd::SaveSettings => self.save_settings(),
                Cmd::Install { spec, source, language } => {
                    let action = Action::FetchImage {
                        source,
                        language,
                        folder: self.images_folder(),
                        cancel: crate::fetch::CancelFlag::default(),
                    };
                    let task = self.run(action);
                    self.after_fetch.push((task, spec));
                    self.show_activity = true;
                }
                Cmd::SaveTemplate(template) => {
                    let name = template.name.clone();
                    match self.templates.save(template) {
                        Ok(()) => self.toast(ToastKind::Success, t!("Template {name} saved", name = name)),
                        Err(e) => self.toast(ToastKind::Error, e),
                    }
                }
                Cmd::CaptureTemplate { id, name, template, replace } => {
                    let action = Action::CaptureTemplate {
                        id,
                        name,
                        template: template.name.clone(),
                        path: template.path.clone(),
                        replace,
                    };
                    let task = self.run(action);
                    self.after_capture.push((task, template));
                }
                Cmd::DeleteTemplate(name) => {
                    let Some(template) = self.templates.find(&name).cloned() else { continue };
                    if template.mode == crate::templates::TemplateMode::Full && !template.path.is_empty() {
                        // The entry goes once its copy has been deleted.
                        self.run(Action::DeleteTemplate { template: template.name, path: template.path });
                    } else if let Err(e) = self.templates.remove(&name) {
                        self.toast(ToastKind::Error, e);
                    }
                }
                Cmd::DescribeTemplate(name, new_name, description) => {
                    if let Err(e) = self.templates.describe(&name, &new_name, &description) {
                        self.toast(ToastKind::Error, e);
                    }
                }
                Cmd::SetLanguage(code) => {
                    self.settings.language = code.clone();
                    self.set_language(&code);
                    self.save_settings();
                }
                Cmd::ReloadLanguages => {
                    let code = self.settings.language.clone();
                    self.set_language(&code);
                    self.toast(ToastKind::Info, t!("Translations reloaded"));
                }
                Cmd::OpenLanguageFolder => match Settings::dir().map(|dir| dir.join("lang")) {
                    Some(dir) => match crate::i18n::prepare_folder(&dir) {
                        Ok(()) => {
                            self.run(Action::OpenPath { path: dir.to_string_lossy().into_owned() });
                        }
                        Err(e) => self.toast(ToastKind::Error, e),
                    },
                    None => self.toast(ToastKind::Error, t!("The settings folder could not be found.")),
                },
                Cmd::NewVm(folder) => {
                    self.open_dialog(Dialog::new_vm(&folder, self.host.as_ref(), self.settings.advanced));
                }
                Cmd::CancelTask(id) => {
                    if let Some(task) = self.tasks.iter().find(|t| t.id == id && t.state == TaskState::Running)
                        && let Some(flag) = task.action.cancel_flag()
                    {
                        flag.cancel();
                    }
                }
                Cmd::SetAdvanced(advanced) => {
                    self.settings.advanced = advanced;
                    if !advanced && self.vm_view.tab == VmTab::Advanced {
                        self.vm_view.tab = VmTab::Overview;
                    }
                    self.save_settings();
                }
            }
        }
    }

    pub fn open_dialog(&mut self, dialog: Dialog) {
        match &dialog {
            Dialog::Switches(_) => {
                self.refresh_switches();
                self.refresh_net_adapters();
            }
            Dialog::NewVm(_) | Dialog::ResetSwitches(_) => self.refresh_switches(),
            Dialog::Gpu(_) => self.request_host_gpus(true),
            Dialog::Disks(form) if !form.path.is_empty() => {
                let path = form.path.clone();
                self.request_vhd_info(&path);
            }
            _ => {}
        }
        self.dialog = Some(dialog);
    }

    pub fn save_settings(&mut self) {
        if !self.options.demo && self.options.screenshots.is_none() {
            self.settings.save();
        }
    }

    pub fn set_dark(&mut self, dark: bool) {
        self.settings.dark = dark;
        self.palette = Palette::new(dark);
        theme::apply(&self.ctx, dark);
        self.save_settings();
    }

    /// Starts background fetches the current view depends on.
    fn housekeeping(&mut self) {
        self.toasts.expire(Instant::now());

        let Selection::Vm(id) = self.selection.clone() else { return };
        let Some(vm) = self.vm(&id).cloned() else { return };
        let view = &mut self.vm_view;
        if view.id != id {
            view.reset_for(&id);
        }
        let due = |at: Option<Instant>, every: Duration| at.is_none_or(|t| t.elapsed() >= every);

        if !view.details_inflight && (view.details_stale || due(view.details_at, DETAILS_INTERVAL)) {
            view.details_inflight = true;
            view.details_stale = false;
            let vm_id = id.clone();
            self.spawn(move |b| {
                let details = b.vm_details(&vm_id);
                Msg::Details(vm_id, details)
            });
        }

        let view = &mut self.vm_view;
        let wants_thumbnail = view.tab == VmTab::Overview && vm.state.is_active();
        if !wants_thumbnail {
            if !vm.state.is_active() {
                view.thumbnail = None;
            }
        } else if !view.thumb_inflight && due(view.thumb_at, THUMBNAIL_INTERVAL) {
            view.thumb_inflight = true;
            let vm_id = id.clone();
            self.spawn(move |b| {
                let thumbnail = b.thumbnail(&vm_id, 400, 250);
                Msg::Thumbnail(vm_id, thumbnail)
            });
        }
        if self.settings.advanced && self.vm_view.tab == VmTab::Advanced {
            self.request_host_gpus(false);
        }
    }

    /// Files dragged in from Explorer are queued for the selected VM.
    fn handle_dropped_files(&mut self) {
        let dropped: Vec<String> = self.ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_string_lossy().into_owned())
                .filter(|path| !path.is_empty())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        if self.selected_vm().is_some() && self.dialog.is_none() {
            self.vm_view.files.send_queue.extend(dropped);
            self.vm_view.files.send_queue.dedup();
            self.vm_view.tab = VmTab::Files;
        } else {
            self.toast(
                ToastKind::Info,
                t!("Select a virtual machine first, then drop files to send them to it."),
            );
        }
    }

    // -- chrome -------------------------------------------------------------

    fn top_bar(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let frame = Frame::new().fill(p.panel).inner_margin(Margin::symmetric(14, 9));
        egui::Panel::top("top_bar")
            .frame(frame)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let buttons_id = egui::Id::unique("top-bar-buttons");
                    let buttons_width: f32 = ui.data(|data| data.get_temp(buttons_id)).unwrap_or(0.0);
                    ui.label(RichText::new(icons::CUBE_FOCUS).size(22.0).color(p.accent));
                    ui.label(RichText::new("Super-V Manager").size(16.0).strong());
                    if self.options.demo {
                        widgets::tag(ui, &p, "DEMO", p.warn)
                            .on_hover_text(t!("Simulated host: nothing here touches real virtual machines."));
                    }
                    ui.add_space(10.0);
                    if let Some(host) = &self.host
                        && !host.computer_name.is_empty()
                    {
                        let running = self.vms.iter().filter(|v| v.state.is_active()).count();
                        let text = if host.accessible {
                            t!("{icon}  {computer_name}   ·   {running} of {count} running", icon = icons::DESKTOP_TOWER, computer_name = host.computer_name, running = running, count = self.vms.len())
                        } else {
                            format!("{}  {}", icons::DESKTOP_TOWER, host.computer_name)
                        };
                        let used = host.memory_capacity.saturating_sub(host.memory_available);
                        // The buttons on the right come first: the summary gets what
                        // they left last time and is cut short when that is little.
                        let room = ui.available_width() - buttons_width - 12.0;
                        if room > 60.0 {
                            ui.allocate_ui(egui::vec2(room, ui.available_height()), |ui| {
                                ui.add(egui::Label::new(RichText::new(text).color(p.text_dim)).truncate()).on_hover_text(t!("{os_caption}\n{logical_processors} logical processors\n{size} of {size2} memory in use", os_caption = host.os_caption, logical_processors = host.logical_processors, size = crate::util::fmt_bytes(used), size2 = crate::util::fmt_bytes(host.memory_capacity)));
                            });
                        }
                    }

                    let buttons = ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.menu_button(RichText::new(icons::DOTS_THREE_OUTLINE).size(16.0), |ui| {
                            ui.set_min_width(230.0);
                            if ui.button(widgets::icon_text(icons::GEAR_SIX, t!("Hyper-V settings…"))).clicked() {
                                self.cmds.push(Cmd::Dialog(Dialog::host_settings(self.host.as_ref())));
                                ui.close();
                            }
                            if ui.button(widgets::icon_text(icons::ARROWS_CLOCKWISE, t!("Refresh"))).clicked() {
                                self.cmds.push(Cmd::Refresh);
                                ui.close();
                            }
                            ui.separator();
                            let mut dark = self.settings.dark;
                            if ui.checkbox(&mut dark, t!("Dark theme")).changed() {
                                self.set_dark(dark);
                            }
                            ui.menu_button(widgets::icon_text(icons::TRANSLATE, t!("Language")), |ui| {
                                ui.set_min_width(220.0);
                                let chosen = self.settings.language.clone();
                                if ui.radio(chosen.is_empty(), t!("Same as Windows")).clicked() {
                                    self.cmds.push(Cmd::SetLanguage(String::new()));
                                    ui.close();
                                }
                                // English is the first entry of the list itself.
                                for language in &self.languages {
                                    if ui.radio(chosen == language.code, &language.name).on_hover_text(&language.code).clicked() {
                                        self.cmds.push(Cmd::SetLanguage(language.code.clone()));
                                        ui.close();
                                    }
                                }
                                ui.separator();
                                if ui
                                    .button(widgets::icon_text(icons::FOLDER_OPEN, t!("Add or edit a translation…")))
                                    .on_hover_text(t!("Opens the folder for language files. It holds a template with every text and a short guide."))
                                    .clicked()
                                {
                                    self.cmds.push(Cmd::OpenLanguageFolder);
                                    ui.close();
                                }
                                if ui.button(widgets::icon_text(icons::ARROWS_CLOCKWISE, t!("Reload translations"))).clicked() {
                                    self.cmds.push(Cmd::ReloadLanguages);
                                    ui.close();
                                }
                            });
                            ui.separator();
                            if ui.button(widgets::icon_text(icons::INFO, t!("About"))).clicked() {
                                self.cmds.push(Cmd::Dialog(Dialog::About));
                                ui.close();
                            }
                        });
                        // Easy or Advanced, always in view.
                        ui.scope(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            let advanced = self.settings.advanced;
                            if ui
                                .selectable_label(advanced, t!("Advanced"))
                                .on_hover_text(t!("Every setting, and extras such as GPU acceleration"))
                                .clicked()
                                && !advanced
                            {
                                self.cmds.push(Cmd::SetAdvanced(true));
                            }
                            if ui
                                .selectable_label(!advanced, t!("Easy"))
                                .on_hover_text(t!("Only what most people need"))
                                .clicked()
                                && advanced
                            {
                                self.cmds.push(Cmd::SetAdvanced(false));
                            }
                        });
                        ui.separator();
                        if ui
                            .button(widgets::icon_text(icons::HARD_DRIVES, t!("Disks")))
                            .on_hover_text(t!("Create, inspect and edit virtual hard disks"))
                            .clicked()
                        {
                            self.cmds.push(Cmd::Dialog(Dialog::disks("")));
                        }
                        if ui
                            .button(widgets::icon_text(icons::NETWORK, t!("Switches")))
                            .on_hover_text(t!("Virtual switch manager"))
                            .clicked()
                        {
                            self.cmds.push(Cmd::Dialog(Dialog::switches()));
                        }
                        if ui
                            .button(widgets::icon_text(icons::STACK, t!("Templates")))
                            .on_hover_text(t!("Saved starting points for new virtual machines"))
                            .clicked()
                        {
                            self.cmds.push(Cmd::Dialog(Dialog::templates()));
                        }
                        if ui
                            .button(widgets::icon_text(icons::DOWNLOAD_SIMPLE, t!("Import")))
                            .on_hover_text(t!("Import a virtual machine"))
                            .clicked()
                        {
                            self.cmds.push(Cmd::Dialog(Dialog::import()));
                        }
                        if widgets::primary_button(ui, &p, widgets::icon_text(icons::PLUS, t!("New VM"))).clicked() {
                            let folder = self.current_folder();
                            self.cmds.push(Cmd::NewVm(folder));
                        }
                    });
                    let width = buttons.response.rect.width();
                    if (width - buttons_width).abs() > 0.5 {
                        ui.data_mut(|data| data.insert_temp(buttons_id, width));
                        ui.ctx().request_repaint();
                    }
                });
            });
    }

    /// The folder new items are created in: the selected folder, or the
    /// folder of the selected VM.
    pub fn current_folder(&self) -> String {
        match &self.selection {
            Selection::Folder(path) => path.clone(),
            Selection::Vm(id) => self
                .vm(id)
                .map(|v| folders::folder_of(&v.name))
                .unwrap_or_default(),
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let frame = Frame::new().fill(p.panel).inner_margin(Margin::symmetric(12, 5));
        egui::Panel::bottom("status_bar")
            .frame(frame)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let running = self.running_tasks();
                    let failed = self
                        .tasks
                        .iter()
                        .filter(|t| matches!(t.state, TaskState::Failed(_)))
                        .count();
                    let label = if running > 0 {
                        ui.spinner();
                        let current = self
                            .tasks
                            .iter()
                            .rev()
                            .find(|t| t.state == TaskState::Running)
                            .map(|t| t.title.clone())
                            .unwrap_or_default();
                        if running == 1 { current } else { t!("{current}  (+{running} more)", current = current, running = running - 1) }
                    } else {
                        t!("{icon}  Activity", icon = icons::LIST_CHECKS)
                    };
                    let caret = if self.show_activity { icons::CARET_DOWN } else { icons::CARET_UP };
                    if ui
                        .add(egui::Button::new(RichText::new(format!("{label}  {caret}")).size(12.5)).frame_when_inactive(false))
                        .on_hover_text(t!("Show or hide recent activity"))
                        .clicked()
                    {
                        self.show_activity = !self.show_activity;
                    }
                    if failed > 0 {
                        widgets::tag(ui, &p, &format!("{failed} failed"), p.danger);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(self.backend.label()).size(12.0).color(p.text_dim));
                        if let Some(host) = &self.host
                            && host.accessible
                        {
                            let used = host.memory_capacity.saturating_sub(host.memory_available);
                            ui.label(
                                RichText::new(t!("Host memory {size} / {size2}   ·", size = crate::util::fmt_bytes(used), size2 = crate::util::fmt_bytes(host.memory_capacity)))
                                .size(12.0)
                                .color(p.text_dim),
                            );
                        }
                    });
                });
            });
    }

    fn activity_panel(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let frame = Frame::new().fill(p.panel).inner_margin(Margin::symmetric(12, 8));
        egui::Panel::bottom("activity")
            .frame(frame)
            .resizable(true)
            .default_size(190.0)
            .size_range(110.0..=420.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t!("Activity")).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::icon_button(ui, icons::X, t!("Close")).clicked() {
                            self.show_activity = false;
                        }
                        let finished = self.tasks.iter().any(|t| t.state != TaskState::Running);
                        if ui.add_enabled(finished, egui::Button::new(t!("Clear finished")).small()).clicked() {
                            self.tasks.retain(|t| t.state == TaskState::Running);
                        }
                    });
                });
                let mut cancel = None;
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    if self.tasks.is_empty() {
                        ui.label(RichText::new(t!("Nothing has happened yet.")).color(p.text_dim));
                    }
                    for task in self.tasks.iter().rev() {
                        ui.horizontal_top(|ui| {
                            match &task.state {
                                TaskState::Running => {
                                    ui.add(egui::Spinner::new().size(14.0));
                                }
                                TaskState::Done => {
                                    ui.label(RichText::new(icons::CHECK_CIRCLE).color(p.running));
                                }
                                TaskState::Failed(_) => {
                                    ui.label(RichText::new(icons::X_CIRCLE).color(p.danger));
                                }
                            }
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.horizontal(|ui| {
                                    ui.label(&task.title);
                                    let elapsed = task
                                        .finished
                                        .unwrap_or_else(Instant::now)
                                        .duration_since(task.started);
                                    ui.label(
                                        RichText::new(crate::util::fmt_duration(elapsed.as_secs()))
                                            .size(12.0)
                                            .color(p.text_dim),
                                    );
                                    if task.state == TaskState::Running
                                        && let Some(flag) = task.action.cancel_flag()
                                    {
                                        if flag.is_cancelled() {
                                            ui.label(RichText::new(t!("stopping…")).size(12.0).color(p.text_dim));
                                        } else if ui.add(egui::Button::new(t!("Cancel")).small()).clicked() {
                                            cancel = Some(task.id);
                                        }
                                    }
                                });
                                match &task.state {
                                    TaskState::Running => {
                                        if let Some(progress) = &task.progress {
                                            ui.horizontal(|ui| {
                                                if let Some(percent) = progress.percent {
                                                    widgets::meter(ui, &p, percent as f32 / 100.0, 140.0, p.accent);
                                                }
                                                ui.label(RichText::new(&progress.message).size(12.0).color(p.text_dim));
                                            });
                                        }
                                    }
                                    TaskState::Failed(error) => {
                                        ui.add(
                                            egui::Label::new(RichText::new(error).size(12.5).color(p.danger))
                                                .wrap()
                                                .selectable(true),
                                        );
                                    }
                                    TaskState::Done => {
                                        if let Some(note) = &task.note {
                                            ui.add(
                                                egui::Label::new(RichText::new(note).size(12.5).color(p.text_dim))
                                                    .wrap()
                                                    .selectable(true),
                                            );
                                        }
                                    }
                                }
                            });
                        });
                        ui.add_space(2.0);
                    }
                });
                if let Some(id) = cancel {
                    self.cmds.push(Cmd::CancelTask(id));
                }
            });
    }

    /// Explains why Hyper-V cannot be used, when that is the case.
    fn host_banner(&mut self, ui: &mut Ui) {
        let p = self.palette;
        if let Some(reason) = &self.options.demo_reason {
            widgets::info(ui, &p, reason);
            ui.add_space(8.0);
        }
        let Some(host) = &self.host else { return };
        if host.accessible || host.error.is_empty() {
            return;
        }
        let error = host.error.clone();
        let needs_rights = host.module_available && !host.is_admin && !host.is_hyperv_admin;
        widgets::card(ui, &p, |ui| {
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(icons::SHIELD_WARNING).size(26.0).color(p.warn));
                ui.vertical(|ui| {
                    ui.label(RichText::new(t!("Hyper-V is not available")).size(16.0).strong());
                    ui.add(egui::Label::new(RichText::new(&error).color(p.text_dim)).wrap().selectable(true));
                    if needs_rights {
                        ui.add_space(2.0);
                        widgets::hint(
                            ui,
                            &p,
                            t!("Managing Hyper-V needs administrator rights, or membership of the local \"Hyper-V Administrators\" group (sign out and back in after being added)."),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if cfg!(windows)
                                && widgets::primary_button(
                                    ui,
                                    &p,
                                    widgets::icon_text(icons::SHIELD_CHECK, t!("Restart as administrator")),
                                )
                                .clicked()
                            {
                                self.cmds.push(Cmd::Run(Action::RestartElevated));
                            }
                            if ui.button(widgets::icon_text(icons::ARROWS_CLOCKWISE, t!("Try again"))).clicked() {
                                self.cmds.push(Cmd::Refresh);
                            }
                        });
                    }
                });
            });
        });
        ui.add_space(10.0);
    }

    /// Hyper-V answered that it cannot be managed from this session.
    fn host_unavailable(&self) -> bool {
        self.host.as_ref().is_some_and(|h| !h.accessible && !h.error.is_empty())
    }

    fn central(&mut self, ui: &mut Ui) {
        self.host_banner(ui);
        if self.host_unavailable() && self.vms.is_empty() {
            // Nothing can be listed or created; the banner says why.
            return;
        }
        if !self.vms_loaded {
            ui.vertical_centered(|ui| {
                ui.add_space(80.0);
                ui.spinner();
                ui.label(RichText::new(t!("Connecting to Hyper-V…")).color(self.palette.text_dim));
            });
            return;
        }
        match self.selection.clone() {
            Selection::Folder(path) => self.folder_view(ui, &path),
            Selection::Vm(id) => {
                if self.vm(&id).is_some() {
                    self.vm_view_ui(ui, &id);
                } else {
                    self.selection = Selection::Folder(String::new());
                }
            }
        }
    }

    /// Clickable path leading to the current folder or VM.
    pub(crate) fn breadcrumbs(&mut self, ui: &mut Ui, folder: &str, leaf: Option<&str>) {
        let p = self.palette;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let crumb = |ui: &mut Ui, text: String, strong: bool| {
                let text = if strong { RichText::new(text).strong() } else { RichText::new(text).color(p.text_dim) };
                ui.add(egui::Button::new(text).frame_when_inactive(false))
            };
            let at_root = folder.is_empty() && leaf.is_none();
            if crumb(ui, t!("{icon}  All virtual machines", icon = icons::HOUSE), at_root).clicked() {
                self.cmds.push(Cmd::Select(Selection::Folder(String::new())));
            }
            let mut path = String::new();
            let segments: Vec<&str> = folder.split('/').filter(|s| !s.is_empty()).collect();
            for (i, segment) in segments.iter().enumerate() {
                ui.label(RichText::new(icons::CARET_RIGHT).size(11.0).color(p.text_dim));
                if !path.is_empty() {
                    path.push('/');
                }
                path.push_str(segment);
                let last = i + 1 == segments.len() && leaf.is_none();
                if crumb(ui, (*segment).to_owned(), last).clicked() {
                    self.cmds.push(Cmd::Select(Selection::Folder(path.clone())));
                }
            }
            if let Some(leaf) = leaf {
                ui.label(RichText::new(icons::CARET_RIGHT).size(11.0).color(p.text_dim));
                ui.add_space(6.0);
                ui.label(RichText::new(leaf).strong());
            }
        });
    }

    /// Context-menu entries shared by every place a VM appears.
    pub(crate) fn vm_menu(ui: &mut Ui, p: &Palette, vm: &VmSummary, busy: bool, cmds: &mut Vec<Cmd>) {
        ui.set_min_width(200.0);
        let id = || vm.id.clone();
        let name = || vm.name.clone();
        let item = |ui: &mut Ui, enabled: bool, icon: &str, label: &str| -> bool {
            let clicked = ui
                .add_enabled(enabled && !busy, egui::Button::new(widgets::icon_text(icon, label)))
                .clicked();
            if clicked {
                ui.close();
            }
            clicked
        };
        if item(ui, true, icons::MONITOR, t!("Open console")) {
            cmds.push(Cmd::Console(id()));
        }
        if item(ui, true, icons::APP_WINDOW, t!("Open in Virtual Machine Connection")) {
            cmds.push(Cmd::Run(Action::Connect { id: id(), name: name() }));
        }
        ui.separator();
        let s = vm.state;
        if s.can_resume() {
            if item(ui, true, icons::PLAY, t!("Resume")) {
                cmds.push(Cmd::Run(Action::Resume { id: id(), name: name() }));
            }
        } else if item(ui, s.can_start(), icons::PLAY, t!("Start")) {
            cmds.push(Cmd::Run(Action::Start { id: id(), name: name() }));
        }
        if item(ui, s.can_shut_down(), icons::POWER, t!("Shut down")) {
            cmds.push(Cmd::Run(Action::ShutDown { id: id(), name: name() }));
        }
        if item(ui, s.can_turn_off(), icons::PLUGS, t!("Turn off")) {
            cmds.push(Cmd::Dialog(Dialog::confirm(
                t!("Turn off virtual machine"),
                t!("Turning off {name} is like pulling the power cord: unsaved data in the guest is lost.", name = folders::leaf(&vm.name)),
                t!("Turn off"),
                true,
                Action::TurnOff { id: id(), name: name() },
            )));
        }
        if item(ui, s.can_pause(), icons::PAUSE, t!("Pause")) {
            cmds.push(Cmd::Run(Action::Pause { id: id(), name: name() }));
        }
        if item(ui, s.can_save(), icons::FLOPPY_DISK, t!("Save state")) {
            cmds.push(Cmd::Run(Action::Save { id: id(), name: name() }));
        }
        if item(ui, s.can_reset(), icons::ARROW_COUNTER_CLOCKWISE, t!("Reset")) {
            cmds.push(Cmd::Dialog(Dialog::confirm(
                t!("Reset virtual machine"),
                t!("Resetting {name} restarts it immediately without shutting the guest down.", name = folders::leaf(&vm.name)),
                t!("Reset"),
                true,
                Action::Reset { id: id(), name: name() },
            )));
        }
        if s == VmState::Saved && item(ui, true, icons::ERASER, t!("Delete saved state")) {
            cmds.push(Cmd::Dialog(Dialog::confirm(
                t!("Delete saved state"),
                t!("The virtual machine will start as if it had been turned off; unsaved guest data is lost.").into(),
                t!("Delete saved state"),
                true,
                Action::DeleteSavedState { id: id(), name: name() },
            )));
        }
        ui.separator();
        if item(ui, s.can_checkpoint(), icons::CAMERA, t!("Checkpoint")) {
            cmds.push(Cmd::Run(Action::Checkpoint { id: id(), name: name(), checkpoint_name: String::new() }));
        }
        if item(ui, true, icons::PENCIL_SIMPLE, t!("Rename…")) {
            cmds.push(Cmd::Dialog(Dialog::rename_vm(vm)));
        }
        if item(ui, true, icons::FOLDER_SIMPLE, t!("Move to folder…")) {
            cmds.push(Cmd::Dialog(Dialog::move_vm(vm)));
        }
        if item(ui, true, icons::EXPORT, t!("Export…")) {
            cmds.push(Cmd::Dialog(Dialog::export_vm(vm)));
        }
        if item(ui, true, icons::STACK, t!("Save as template…")) {
            cmds.extend(Dialog::save_template(vm));
        }
        ui.separator();
        let deletable = matches!(s, VmState::Off | VmState::Saved);
        let delete = ui
            .add_enabled(
                deletable && !busy,
                egui::Button::new(RichText::new(widgets::icon_text(icons::TRASH, t!("Delete…"))).color(p.danger)),
            )
            .on_disabled_hover_text(t!("Turn the virtual machine off first."));
        if delete.clicked() {
            cmds.push(Cmd::Dialog(Dialog::delete_vm(vm)));
            ui.close();
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump();
        self.housekeeping();
        self.console_housekeeping();
        self.check_shots_deadline();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_dropped_files();
        if self.console_fills_window() {
            egui::CentralPanel::default()
                .frame(Frame::new().fill(Color32::BLACK))
                .show(ui, |ui| self.console_window_ui(ui));
            self.dialogs_ui();
            self.toasts.show(&self.ctx, &self.palette);
            self.console_frame_done();
            self.apply_cmds();
            self.run_shots();
            return;
        }
        self.top_bar(ui);
        self.status_bar(ui);
        if self.show_activity {
            self.activity_panel(ui);
        }
        self.sidebar(ui);
        let p = self.palette;
        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.bg).inner_margin(Margin::symmetric(20, 14)))
            .show(ui, |ui| self.central(ui));
        self.dialogs_ui();
        self.toasts.show(&self.ctx, &self.palette);
        self.console_frame_done();
        self.apply_cmds();
        self.run_shots();
    }
}

fn spawn_poller(backend: Arc<dyn Backend>, tx: Sender<Msg>, ctx: egui::Context, wake: Arc<Wake>) {
    std::thread::spawn(move || {
        let mut tick: u64 = 0;
        loop {
            // Host facts change rarely; VM state is what needs to be fresh.
            if tick.is_multiple_of(8) && tx.send(Msg::Host(backend.host_info())).is_err() {
                return;
            }
            if tx.send(Msg::Vms(backend.list_vms())).is_err() {
                return;
            }
            ctx.request_repaint();
            wake.wait(POLL_INTERVAL);
            tick += 1;
        }
    });
}

/// Names of VMs inside `folder` (recursively), paired with their IDs.
pub fn vms_in_folder<'a>(vms: &'a [VmSummary], folder: &str) -> Vec<&'a VmSummary> {
    vms.iter()
        .filter(|v| folders::is_within(&folders::folder_of(&v.name), folder))
        .collect()
}

pub fn selected_set(set: &HashSet<String>) -> Vec<String> {
    let mut items: Vec<String> = set.iter().cloned().collect();
    items.sort();
    items
}
