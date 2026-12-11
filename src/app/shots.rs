//! Renders a fixed tour of the interface to PNG files (`--screenshot <dir>`).
//!
//! Used with the demo backend to review the interface without a display
//! being watched, and to produce documentation images.

use super::dialogs::Dialog;
use super::vm_view::VmTab;
use super::{App, Selection, ToastKind};
use crate::model::VmState;
use eframe::egui;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Slot = Arc<Mutex<Option<Arc<egui::ColorImage>>>>;

enum Phase {
    Setup,
    Settle(Instant),
    Capturing,
}

struct Step {
    name: &'static str,
    setup: fn(&mut App),
}

pub struct ShotRunner {
    dir: PathBuf,
    /// The view the tour started at.
    first: usize,
    index: usize,
    phase: Phase,
    slot: Slot,
    started: Instant,
}

const SETTLE: Duration = Duration::from_millis(1200);
const TIMEOUT: Duration = Duration::from_secs(120);

fn select_vm(app: &mut App, name: &str, tab: VmTab) {
    app.dialog = None;
    if let Some(id) = app.vms.iter().find(|v| v.name == name).map(|v| v.id.clone()) {
        app.select(Selection::Vm(id));
        app.vm_view.tab = tab;
    }
}

const STEPS: &[Step] = &[
    Step {
        name: "01-home",
        setup: |app| app.select(Selection::Folder(String::new())),
    },
    Step {
        name: "02-folder",
        setup: |app| app.select(Selection::Folder("Lab".into())),
    },
    Step {
        name: "03-vm-overview",
        setup: |app| select_vm(app, "TestOne/Test", VmTab::Overview),
    },
    Step {
        name: "04-vm-settings",
        setup: |app| select_vm(app, "TestOne/Test", VmTab::Settings),
    },
    Step {
        name: "05-vm-storage",
        setup: |app| select_vm(app, "TestOne/Test", VmTab::Storage),
    },
    Step {
        name: "06-vm-network",
        setup: |app| select_vm(app, "TestOne/Test", VmTab::Network),
    },
    Step {
        name: "07-vm-checkpoints",
        setup: |app| select_vm(app, "TestOne/Test", VmTab::Checkpoints),
    },
    Step {
        name: "08-vm-files",
        setup: |app| {
            select_vm(app, "TestOne/Test", VmTab::Files);
            let files = &mut app.vm_view.files;
            files.send_queue = vec!["C:\\Users\\me\\Downloads\\installer.msi".into(), "C:\\Projects\\website".into()];
            files.cred.user = "Administrator".into();
            files.cred.password = "demo".into();
            app.request_guest_listing("C:\\Users\\Administrator".into());
        },
    },
    Step {
        name: "09-vm-advanced-gpu",
        setup: |app| {
            app.settings.advanced = true;
            select_vm(app, "Games/Windows 11 Gaming", VmTab::Advanced);
        },
    },
    Step {
        name: "10-dialog-gpu",
        setup: |app| {
            // A powered-off VM without a GPU yet shows the full setup dialog.
            match app.vms.iter().find(|v| v.name == "TestOne/TestTwo").cloned() {
                Some(vm) => {
                    app.select(Selection::Vm(vm.id.clone()));
                    app.vm_view.tab = VmTab::Advanced;
                    app.open_dialog(Dialog::gpu(&vm, None));
                }
                // On a real host the dialog still shows that host's GPUs.
                None => {
                    let example = crate::model::VmSummary { name: "Example".into(), ..Default::default() };
                    app.open_dialog(Dialog::gpu(&example, None));
                }
            }
        },
    },
    Step {
        name: "11-dialog-new-vm",
        setup: |app| {
            app.select(Selection::Folder("Lab/Web".into()));
            let mut dialog = Dialog::new_vm("Lab/Web", app.host.as_ref(), true);
            if let Dialog::NewVm(form) = &mut dialog {
                form.custom.name = "Cache".into();
            }
            app.open_dialog(dialog);
        },
    },
    Step {
        name: "12-dialog-disks",
        setup: |app| {
            let path = app
                .vm_view
                .details
                .as_ref()
                .and_then(|d| d.disks.first())
                .map(|d| d.path.clone())
                .unwrap_or_else(|| "C:\\Hyper-V\\Virtual Hard Disks\\Test.vhdx".into());
            app.open_dialog(Dialog::disks(&path));
        },
    },
    Step {
        name: "13-dialog-switches",
        setup: |app| app.open_dialog(Dialog::switches()),
    },
    Step {
        name: "14-search",
        setup: |app| {
            app.dialog = None;
            app.search = "web".into();
            app.select(Selection::Folder(String::new()));
        },
    },
    Step {
        name: "15-light-vm",
        setup: |app| {
            app.search.clear();
            app.set_dark(false);
            select_vm(app, "TestOne/Test", VmTab::Overview);
        },
    },
    Step {
        name: "16-light-home",
        setup: |app| app.select(Selection::Folder(String::new())),
    },
    Step {
        name: "17-console",
        setup: |app| {
            app.set_dark(true);
            select_vm(app, "TestOne/Test", VmTab::Console);
        },
    },
    Step {
        name: "18-console-typing",
        setup: |app| {
            select_vm(app, "TestOne/Test", VmTab::Console);
            app.console_demo_input("uname -a\n", &[0x47, 0x48, 0x49, 0x4E, 0x4F]);
        },
    },
    Step {
        // Same VM as the step before, so its console is already connected.
        name: "19-console-full-window",
        setup: |app| app.set_console_full_window(true),
    },
    Step {
        name: "20-console-off",
        setup: |app| select_vm(app, "TestOne/TestTwo", VmTab::Console),
    },
    Step {
        name: "21-notifications",
        setup: |app| {
            select_vm(app, "TestOne/Test", VmTab::Overview);
            app.toast(
                ToastKind::Info,
                "The installer image was put first in the boot order, ahead of the new disk.",
            );
            app.toast(
                ToastKind::Error,
                "Start Cache failed\nNot enough memory in the system to start the virtual machine.",
            );
            app.toast(ToastKind::Success, "Create virtual machine Cache: done");
        },
    },
    Step {
        name: "22-vm-settings-advanced",
        setup: |app| {
            app.settings.advanced = true;
            select_vm(app, "TestOne/Test", VmTab::Settings);
        },
    },
    Step {
        name: "23-new-vm-easy-windows",
        setup: |app| {
            app.settings.advanced = false;
            app.select(Selection::Folder("Lab/Web".into()));
            let mut dialog = Dialog::new_vm("Lab/Web", app.host.as_ref(), false);
            if let Dialog::NewVm(form) = &mut dialog {
                form.easy.set_iso_labelled("C:\\ISO\\Win11_25H2_English_x64.iso", "CCCOMA_X64FRE_EN-US_DV9");
                form.easy.user = "Sam".into();
                form.easy.password = "correct horse".into();
            }
            app.open_dialog(dialog);
        },
    },
    Step {
        name: "24-new-vm-easy-ubuntu",
        setup: |app| {
            let mut dialog = Dialog::new_vm("Lab/Web", app.host.as_ref(), false);
            if let Dialog::NewVm(form) = &mut dialog {
                form.easy.os = super::dialogs::EasyOs::UbuntuDesktop;
                form.easy.user = "sam".into();
                form.easy.password = "correct horse".into();
            }
            app.open_dialog(dialog);
        },
    },
    Step {
        name: "25-new-vm-from-template",
        setup: |app| {
            let mut dialog = Dialog::new_vm("Lab/Web", app.host.as_ref(), false);
            if let Dialog::NewVm(form) = &mut dialog {
                form.mode = super::dialogs::NewVmMode::Template;
            }
            app.open_dialog(dialog);
        },
    },
    Step {
        name: "26-templates",
        setup: |app| app.open_dialog(Dialog::templates()),
    },
    Step {
        name: "27-save-template",
        setup: |app| {
            select_vm(app, "TestOne/TestTwo", VmTab::Overview);
            if let Some(vm) = app.vms.iter().find(|v| v.name == "TestOne/TestTwo").cloned() {
                let mut form = super::dialogs::SaveTemplateForm::new(&vm);
                form.mode = crate::templates::TemplateMode::Full;
                app.open_dialog(Dialog::SaveTemplate(form));
            }
        },
    },
    Step {
        name: "28-folder-switch",
        setup: |app| {
            app.select(Selection::Folder("Lab/Web".into()));
            app.open_dialog(Dialog::switches_for_folder("Lab/Web"));
        },
    },
    Step {
        name: "29-reset-switches",
        setup: |app| {
            let form = super::dialogs::ResetSwitchesForm::new(&app.switches);
            app.open_dialog(Dialog::ResetSwitches(form));
        },
    },
    Step {
        name: "30-folder-with-switch",
        setup: |app| {
            app.dialog = None;
            app.select(Selection::Folder("Lab/Web".into()));
        },
    },
    Step {
        name: "31-french",
        setup: |app| {
            app.set_language("fr");
            select_vm(app, "TestOne/Test", VmTab::Overview);
        },
    },
    Step {
        name: "32-french-new-vm",
        setup: |app| {
            app.open_dialog(Dialog::new_vm("Lab/Web", app.host.as_ref(), false));
        },
    },
    Step {
        // Back to the language of the tour (English unless --language says
        // otherwise), so that a tour started midway is in it too.
        name: "33-activity",
        setup: |app| {
            let language = app.options.language.clone().unwrap_or_else(|| "en".to_owned());
            app.set_language(&language);
            app.dialog = None;
            app.show_activity = true;
            select_vm(app, "TestOne/Test", VmTab::Overview);
        },
    },
    Step {
        // The tallest form: a version, a warning, a language and two notes.
        name: "34-new-vm-windows-server",
        setup: |app| {
            app.show_activity = false;
            app.select(Selection::Folder("Lab/Web".into()));
            let mut dialog = Dialog::new_vm("Lab/Web", app.host.as_ref(), false);
            if let Dialog::NewVm(form) = &mut dialog {
                form.easy.os = super::dialogs::EasyOs::WindowsServer;
                form.easy.server = super::dialogs::SERVER_VERSIONS.len() - 1;
                form.easy.language = "fr-fr".into();
                form.easy.user = "Sam".into();
                form.easy.password = "correct horse".into();
            }
            app.open_dialog(dialog);
        },
    },
    Step {
        name: "35-new-vm-arch",
        setup: |app| {
            let mut dialog = Dialog::new_vm("Lab/Web", app.host.as_ref(), false);
            if let Dialog::NewVm(form) = &mut dialog {
                form.easy.os = super::dialogs::EasyOs::Arch;
            }
            app.open_dialog(dialog);
        },
    },
    Step {
        name: "36-checked-image",
        setup: |app| {
            app.dialog = None;
            app.show_activity = true;
            select_vm(app, "TestOne/Test", VmTab::Overview);
            let now = Instant::now();
            app.tasks.push(super::Task {
                id: u64::MAX,
                title: "Check Win11_25H2_English_x64.iso against Microsoft's checksums".into(),
                action: crate::backend::Action::CheckImage { path: String::new(), cancel: Default::default() },
                state: super::TaskState::Done,
                progress: None,
                started: now - Duration::from_secs(21),
                finished: Some(now),
                note: Some(
                    "Win11_25H2_English_x64.iso is genuine: its SHA-256 is the one Microsoft publishes for Windows 11, English 64-bit.\nSHA-256: d141f6030fed50f75e2b03e1eb2e53646c4b21e5386047cb860af5223f102a32"
                        .into(),
                ),
            });
        },
    },
];

impl ShotRunner {
    /// A tour of every view, or of those from the first one whose name
    /// starts with `from`.
    pub fn new(dir: PathBuf, from: Option<&str>) -> Self {
        let index = from.and_then(|from| STEPS.iter().position(|step| step.name.starts_with(from))).unwrap_or(0);
        Self {
            dir,
            first: index,
            index,
            phase: Phase::Setup,
            slot: Slot::default(),
            started: Instant::now(),
        }
    }
}

/// A screenshot as a PNG file: without transparency, which a screenshot
/// does not have, and compressed as far as the format goes, because these
/// pictures end up in the documentation.
fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    if rgba.len() != width as usize * height as usize * 4 {
        return Err("screenshot has an unexpected size".into());
    }
    let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|pixel| [pixel[0], pixel[1], pixel[2]]).collect();
    let mut file = Vec::new();
    PngEncoder::new_with_quality(&mut file, CompressionType::Best, FilterType::Adaptive)
        .write_image(&rgb, width, height, image::ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    Ok(file)
}

fn save(image: &egui::ColorImage, path: &std::path::Path) -> Result<(), String> {
    let file = encode_png(image.as_raw(), image.width() as u32, image.height() as u32)?;
    std::fs::write(path, file).map_err(|e| e.to_string())
}

impl App {
    /// The view has the data it needs to be drawn completely.
    fn shot_ready(&self) -> bool {
        if !self.vms_loaded || self.host.is_none() {
            return false;
        }
        if matches!(self.dialog, Some(Dialog::Gpu(_))) && self.host_gpus.is_none() {
            return false;
        }
        match &self.selection {
            Selection::Folder(_) => true,
            Selection::Vm(id) => {
                let Some(vm) = self.vm(id) else { return false };
                let view = &self.vm_view;
                let details = view.id == *id && view.details.is_some();
                let thumbnail = view.tab != VmTab::Overview || vm.state != VmState::Running || view.thumbnail.is_some();
                let files = view.tab != VmTab::Files || !view.files.loading;
                let console = view.tab != VmTab::Console || !vm.state.is_active() || self.console.has_picture();
                details && thumbnail && files && console
            }
        }
    }

    /// The tour is driven from the UI pass, which the framework stops running
    /// for a window that is minimized or hidden. This is called with the rest
    /// of the logic, which keeps ticking, so that a tour that cannot go on
    /// ends with an error instead of waiting for ever.
    pub(super) fn check_shots_deadline(&self) {
        let Some(runner) = &self.shots else { return };
        if runner.started.elapsed() > TIMEOUT + Duration::from_secs(5) {
            eprintln!("screenshot tour timed out at step {}: the window is not being drawn (is it minimized?)", runner.index + 1);
            std::process::exit(2);
        }
        self.ctx.request_repaint_after(Duration::from_secs(1));
    }

    pub(super) fn run_shots(&mut self) {
        let Some(mut runner) = self.shots.take() else { return };
        self.ctx.request_repaint();
        let finish = |app: &App, code: i32, message: String| {
            if code == 0 {
                println!("{message}");
            } else {
                eprintln!("{message}");
            }
            app.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            if code != 0 {
                std::process::exit(code);
            }
        };
        if runner.started.elapsed() > TIMEOUT {
            finish(self, 2, format!("screenshot tour timed out at step {}", runner.index + 1));
            return;
        }
        if !self.vms_loaded || self.host.is_none() {
            self.shots = Some(runner);
            return;
        }
        match runner.phase {
            Phase::Setup => {
                if let Err(e) = std::fs::create_dir_all(&runner.dir) {
                    finish(self, 2, format!("cannot create {}: {e}", runner.dir.display()));
                    return;
                }
                self.toasts.clear();
                (STEPS[runner.index].setup)(self);
                runner.phase = Phase::Settle(Instant::now() + SETTLE);
            }
            Phase::Settle(until) => {
                if Instant::now() >= until && self.shot_ready() {
                    let slot = runner.slot.clone();
                    let ctx = self.ctx.clone();
                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
                        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(image);
                        ctx.request_repaint();
                    })));
                    runner.phase = Phase::Capturing;
                }
            }
            Phase::Capturing => {
                let image = runner.slot.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(image) = image {
                    let path = runner.dir.join(format!("{}.png", STEPS[runner.index].name));
                    if let Err(e) = save(&image, &path) {
                        finish(self, 2, format!("cannot save {}: {e}", path.display()));
                        return;
                    }
                    runner.index += 1;
                    runner.phase = Phase::Setup;
                    if runner.index == STEPS.len() {
                        finish(self, 0, format!("saved {} screenshots to {}", STEPS.len() - runner.first, runner.dir.display()));
                        return;
                    }
                }
            }
        }
        self.shots = Some(runner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screenshot_is_saved_as_the_picture_it_is() {
        // A small picture with flat areas and a gradient, like the interface.
        let (width, height) = (64u32, 40u32);
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let flat = x < 40;
                rgba.extend([if flat { 24 } else { (x * 4) as u8 }, if flat { 26 } else { (y * 6) as u8 }, 32, 255]);
            }
        }
        let file = encode_png(&rgba, width, height).unwrap();
        let back = image::load_from_memory(&file).unwrap();
        assert_eq!((back.width(), back.height()), (width, height));
        // No transparency is stored, and every pixel is the one that was drawn.
        assert_eq!(back.color(), image::ColorType::Rgb8);
        assert_eq!(back.to_rgba8().into_raw(), rgba);
        // A picture of the wrong size is refused instead of saved skewed.
        assert!(encode_png(&rgba[4..], width, height).is_err());
    }

    #[test]
    fn every_view_of_the_tour_has_a_name_of_its_own() {
        let mut names: Vec<&str> = STEPS.iter().map(|step| step.name).collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count);
    }
}
