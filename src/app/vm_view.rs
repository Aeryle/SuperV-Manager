//! Central view for one virtual machine: header, tabs, overview and settings.

use super::dialogs::Dialog;
use super::theme::Palette;
use super::{App, Cmd, Draft, widgets};
use crate::backend::Action;
use crate::folders;
use crate::model::*;
use crate::util::{GB, MB, fmt_bytes, fmt_duration, fmt_relative, fmt_time};
use eframe::egui::{self, Align, CornerRadius, Layout, RichText, Sense, Ui};
use egui_phosphor::regular as icons;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VmTab {
    #[default]
    Overview,
    Console,
    Settings,
    Storage,
    Network,
    Checkpoints,
    Files,
    Advanced,
}

/// State of the Files tab.
#[derive(Default)]
pub struct FilesState {
    /// Host paths waiting to be sent to the guest.
    pub send_queue: Vec<String>,
    pub cred: GuestCredential,
    pub connected: bool,
    pub listing: Option<GuestListing>,
    pub error: Option<String>,
    pub loading: bool,
    pub path_input: String,
    pub selected: HashSet<String>,
    pub new_folder: String,
}

/// Everything shown for the selected VM beyond its summary.
#[derive(Default)]
pub struct VmView {
    pub tab: VmTab,
    /// The VM this state belongs to.
    pub id: String,
    pub details: Option<VmDetails>,
    pub details_error: Option<String>,
    pub(super) details_inflight: bool,
    pub(super) details_at: Option<Instant>,
    pub details_stale: bool,
    pub thumbnail: Option<egui::TextureHandle>,
    /// Why Hyper-V gave no picture of the screen, the last time it was asked.
    pub thumb_error: Option<String>,
    pub(super) thumb_inflight: bool,
    pub(super) thumb_at: Option<Instant>,
    pub processor: Draft<ProcessorSettings>,
    pub memory: Draft<MemorySettings>,
    pub general: Draft<GeneralSettings>,
    /// (enabled, template)
    pub secure_boot: Draft<(bool, String)>,
    pub nics: HashMap<String, Draft<NicConfig>>,
    pub checkpoint_name: String,
    pub new_nic_switch: String,
    pub files: FilesState,
}

impl VmView {
    /// Forgets everything about the previous VM, keeping the open tab.
    pub fn reset_for(&mut self, id: &str) {
        *self = Self {
            tab: self.tab,
            id: id.to_owned(),
            details_stale: true,
            ..Self::default()
        };
    }

    pub fn set_details(&mut self, details: VmDetails) {
        self.processor.sync(&details.processor);
        self.memory.sync(&details.memory);
        self.general.sync(&details.general);
        self.secure_boot.sync(&(
            details.firmware.secure_boot,
            details.firmware.secure_boot_template.clone(),
        ));
        self.nics.retain(|id, _| details.nics.iter().any(|n| n.id == *id));
        for nic in &details.nics {
            self.nics.entry(nic.id.clone()).or_default().sync(&NicConfig::from(nic));
        }
        self.details = Some(details);
        self.details_error = None;
    }
}

/// Apply / Revert buttons shown under a settings group with pending edits.
/// Returns `(apply, revert)`.
pub(super) fn apply_bar(ui: &mut Ui, p: &Palette, dirty: bool, busy: bool) -> (bool, bool) {
    if !dirty {
        return (false, false);
    }
    let mut out = (false, false);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        out.0 = ui.add_enabled(!busy, widgets::primary(p, t!("Apply"))).clicked();
        out.1 = ui.add_enabled(!busy, egui::Button::new(t!("Revert"))).clicked();
        ui.label(RichText::new(t!("Unsaved changes")).size(12.0).color(p.warn));
    });
    out
}

/// A size in GB, rounded to steps of half a GB: "2.5 GB", "4 GB".
/// Anything above nothing is at least one step.
pub fn fmt_gb_steps(bytes: u64) -> String {
    let steps = ((bytes as f64 / GB as f64) * 2.0).round() as u64;
    let steps = if bytes > 0 { steps.max(1) } else { 0 };
    if steps % 2 == 0 { format!("{} {}", steps / 2, t!("GB")) } else { format!("{}.5 {}", steps / 2, t!("GB")) }
}

fn requires_off(ui: &mut Ui, p: &Palette, off: bool) {
    if !off {
        ui.label(RichText::new(icons::LOCK_SIMPLE).size(13.0).color(p.text_dim))
            .on_hover_text(t!("Turn the virtual machine off to change this."));
    }
}

fn metric(ui: &mut Ui, p: &Palette, width: f32, icon: &str, caption: &str, add: impl FnOnce(&mut Ui)) {
    widgets::card_frame(p).show(ui, |ui| {
        ui.set_width(width - 30.0);
        ui.set_height(74.0);
        // The frame inherits the row's horizontal layout; stack its content.
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 3.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon).size(15.0).color(p.text_dim));
                ui.label(RichText::new(caption).size(12.5).color(p.text_dim));
            });
            add(ui);
        });
    });
}

impl App {
    pub(super) fn turn_off_cmd(vm: &VmSummary) -> Cmd {
        Cmd::Dialog(Dialog::confirm(
            t!("Turn off virtual machine"),
            t!("Turning off {name} is like pulling the power cord: unsaved data in the guest is lost.", name = folders::leaf(&vm.name)),
            t!("Turn off"),
            true,
            Action::TurnOff { id: vm.id.clone(), name: vm.name.clone() },
        ))
    }

    pub(super) fn reset_cmd(vm: &VmSummary) -> Cmd {
        Cmd::Dialog(Dialog::confirm(
            t!("Reset virtual machine"),
            t!("Resetting {name} restarts it immediately without shutting the guest down.", name = folders::leaf(&vm.name)),
            t!("Reset"),
            true,
            Action::Reset { id: vm.id.clone(), name: vm.name.clone() },
        ))
    }

    pub(super) fn vm_view_ui(&mut self, ui: &mut Ui, id: &str) {
        let Some(vm) = self.vm(id).cloned() else { return };
        let p = self.palette;
        let busy = self.vm_busy(id);

        self.breadcrumbs(ui, &folders::folder_of(&vm.name), Some(&folders::leaf(&vm.name)));
        ui.add_space(2.0);
        self.vm_header(ui, &vm, busy);
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let mut tabs = vec![
                (VmTab::Overview, icons::GAUGE, t!("Overview")),
                (VmTab::Console, icons::MONITOR, t!("Console")),
                (VmTab::Settings, icons::SLIDERS_HORIZONTAL, t!("Settings")),
                (VmTab::Storage, icons::HARD_DRIVES, t!("Storage")),
                (VmTab::Network, icons::NETWORK, t!("Network")),
                (VmTab::Checkpoints, icons::CAMERA, t!("Checkpoints")),
                (VmTab::Files, icons::FILES, t!("Files")),
            ];
            if self.settings.advanced {
                tabs.push((VmTab::Advanced, icons::LIGHTNING, t!("Advanced")));
            }
            for (tab, icon, label) in tabs {
                let selected = self.vm_view.tab == tab;
                let text = RichText::new(widgets::icon_text(icon, label));
                let text = if selected { text.strong().color(p.accent) } else { text.color(p.text_dim) };
                let response = ui.add(egui::Button::new(text).frame_when_inactive(false).selected(false));
                if selected {
                    let rect = response.rect;
                    ui.painter().hline(rect.x_range(), rect.bottom() + 2.0, egui::Stroke::new(2.0, p.accent));
                }
                if response.clicked() {
                    self.vm_view.tab = tab;
                }
            }
        });
        ui.add_space(2.0);
        ui.separator();

        if self.vm_view.tab == VmTab::Console {
            // The console uses all the room there is and keeps the wheel for
            // the guest, so it lives outside the scrolling area.
            ui.add_space(6.0);
            self.tab_console(ui, &vm, busy);
            return;
        }

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add_space(6.0);
            if self.vm_view.details.is_none() {
                if let Some(error) = &self.vm_view.details_error {
                    widgets::notice(ui, &p, icons::WARNING_CIRCLE, p.danger, error);
                } else if self.vm_view.tab != VmTab::Overview {
                    ui.vertical_centered(|ui| {
                        ui.add_space(40.0);
                        ui.spinner();
                    });
                    return;
                }
            }
            match self.vm_view.tab {
                VmTab::Overview => self.tab_overview(ui, &vm, busy),
                VmTab::Console => {}
                VmTab::Settings => self.tab_settings(ui, &vm, busy),
                VmTab::Storage => self.tab_storage(ui, &vm, busy),
                VmTab::Network => self.tab_network(ui, &vm, busy),
                VmTab::Checkpoints => self.tab_checkpoints(ui, &vm, busy),
                VmTab::Files => self.tab_files(ui, &vm, busy),
                VmTab::Advanced => self.tab_advanced(ui, &vm, busy),
            }
            ui.add_space(12.0);
        });
    }

    fn vm_header(&mut self, ui: &mut Ui, vm: &VmSummary, busy: bool) {
        let p = self.palette;
        let mut cmds = Vec::new();
        let (id, name) = (vm.id.clone(), vm.name.clone());
        ui.horizontal(|ui| {
            ui.label(RichText::new(folders::leaf(&vm.name)).size(22.0).strong());
            let (label, color) = if busy && !vm.state.is_transitional() {
                (t!("Working"), p.busy)
            } else {
                (vm.state.label(), p.state(vm.state))
            };
            widgets::badge(ui, &p, label, color);
            if busy || vm.state.is_transitional() {
                ui.add(egui::Spinner::new().size(15.0));
            }
            if !vm.status.is_empty() && vm.status != "Operating normally" {
                ui.label(RichText::new(&vm.status).color(p.warn));
            }

            // Right-to-left: the first widget added is the right-most one.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button(RichText::new(icons::DOTS_THREE).size(16.0), |ui| {
                    App::vm_menu(ui, &p, vm, busy, &mut cmds);
                });
                let s = vm.state;
                let icon = |ui: &mut Ui, enabled: bool, glyph: &str, tip: &str| {
                    ui.add_enabled(enabled && !busy, egui::Button::new(RichText::new(glyph).size(16.0)))
                        .on_hover_text(tip)
                        .on_disabled_hover_text(tip)
                        .clicked()
                };
                if icon(ui, s.can_checkpoint(), icons::CAMERA, t!("Take a checkpoint")) {
                    cmds.push(Cmd::Run(Action::Checkpoint { id: id.clone(), name: name.clone(), checkpoint_name: String::new() }));
                }
                ui.separator();
                if icon(ui, s.can_reset(), icons::ARROW_COUNTER_CLOCKWISE, t!("Reset")) {
                    cmds.push(App::reset_cmd(vm));
                }
                if icon(ui, s.can_save(), icons::FLOPPY_DISK, t!("Save state")) {
                    cmds.push(Cmd::Run(Action::Save { id: id.clone(), name: name.clone() }));
                }
                if icon(ui, s.can_pause(), icons::PAUSE, t!("Pause")) {
                    cmds.push(Cmd::Run(Action::Pause { id: id.clone(), name: name.clone() }));
                }
                if icon(ui, s.can_turn_off(), icons::PLUGS, t!("Turn off (power cut)")) {
                    cmds.push(App::turn_off_cmd(vm));
                }
                if s.can_resume() {
                    if ui.add_enabled(!busy, widgets::primary(&p, widgets::icon_text(icons::PLAY, t!("Resume")))).clicked() {
                        cmds.push(Cmd::Run(Action::Resume { id: id.clone(), name: name.clone() }));
                    }
                } else if s.can_start() {
                    if ui.add_enabled(!busy, widgets::primary(&p, widgets::icon_text(icons::PLAY, t!("Start")))).clicked() {
                        cmds.push(Cmd::Run(Action::Start { id: id.clone(), name: name.clone() }));
                    }
                } else if ui
                    .add_enabled(s.can_shut_down() && !busy, egui::Button::new(widgets::icon_text(icons::POWER, t!("Shut down"))))
                    .clicked()
                {
                    cmds.push(Cmd::Run(Action::ShutDown { id: id.clone(), name: name.clone() }));
                }
                if ui
                    .button(widgets::icon_text(icons::MONITOR, t!("Console")))
                    .on_hover_text(t!("Open the virtual machine's screen, keyboard and mouse here"))
                    .clicked()
                {
                    cmds.push(Cmd::Console(id.clone()));
                }
            });
        });
        self.cmds.extend(cmds);
    }

    // -- Overview -----------------------------------------------------------

    fn screen_card(&mut self, ui: &mut Ui, vm: &VmSummary, width: f32) {
        let p = self.palette;
        widgets::card_frame(&p).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
            let size = egui::vec2(width - 22.0, (width - 22.0) * 0.625);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let radius = CornerRadius::same(6);
            let screen = if p.dark { egui::Color32::from_rgb(0x0d, 0x0f, 0x13) } else { egui::Color32::from_rgb(0x20, 0x24, 0x2c) };
            ui.painter().rect_filled(rect, radius, screen);
            // Hyper-V's own picture of the screen; failing that, what the
            // console of this virtual machine last showed.
            let picture = self
                .vm_view
                .thumbnail
                .clone()
                .or_else(|| self.console.picture_of(&vm.id))
                .filter(|_| vm.state.is_active());
            match picture {
                Some(texture) => {
                    // Keep the proportions of the guest's screen.
                    let [w, h] = texture.resolution();
                    let scale = (rect.width() / w.max(1) as f32).min(rect.height() / h.max(1) as f32);
                    let fitted = egui::Rect::from_center_size(rect.center(), egui::vec2(w as f32, h as f32) * scale);
                    egui::Image::from_texture(&texture).corner_radius(radius).paint_at(ui, fitted);
                    if vm.state == VmState::Paused {
                        ui.painter().rect_filled(rect, radius, egui::Color32::from_black_alpha(130));
                        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icons::PAUSE_CIRCLE, egui::FontId::proportional(46.0), egui::Color32::WHITE);
                    }
                }
                None => {
                    let (icon, text) = match vm.state {
                        VmState::Off => (icons::POWER, t!("Turned off")),
                        VmState::Saved => (icons::FLOPPY_DISK, t!("State saved")),
                        VmState::Paused => (icons::PAUSE_CIRCLE, t!("Paused")),
                        VmState::Running if self.vm_view.thumb_error.is_some() => (icons::MONITOR, t!("Hyper-V gave no picture of the screen")),
                        VmState::Running if self.vm_view.thumb_at.is_none() => (icons::MONITOR, t!("Fetching the picture…")),
                        VmState::Running => (icons::MONITOR, t!("The screen is blank")),
                        _ => (icons::HOURGLASS_MEDIUM, vm.state.label()),
                    };
                    let dim = egui::Color32::from_rgb(0x8a, 0x92, 0xa3);
                    let reason = self.vm_view.thumb_error.as_deref().filter(|_| vm.state == VmState::Running);
                    let lift = if reason.is_some() { 26.0 } else { 0.0 };
                    ui.painter().text(rect.center() - egui::vec2(0.0, 12.0 + lift), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(40.0), dim);
                    ui.painter().text(rect.center() + egui::vec2(0.0, 26.0 - lift), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(13.5), dim);
                    if let Some(reason) = reason {
                        // The reason itself, so that it can be acted on.
                        let galley = ui.painter().layout(reason.to_owned(), egui::FontId::proportional(11.5), dim, rect.width() - 28.0);
                        let top = rect.center() + egui::vec2(-galley.size().x / 2.0, 20.0);
                        ui.painter().with_clip_rect(rect.shrink(6.0)).galley(top, galley, dim);
                    }
                }
            }
            if response
                .on_hover_text(t!("Double-click to open the console"))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .double_clicked()
            {
                self.cmds.push(Cmd::Console(vm.id.clone()));
            }
        });
    }

    fn tab_overview(&mut self, ui: &mut Ui, vm: &VmSummary, busy: bool) {
        let p = self.palette;
        widgets::cap_width(ui, 1240.0);
        let total = ui.available_width();
        let wide = total > 900.0;
        let screen_width = if wide { 400.0 } else { total.min(520.0) };
        let history = self.history.get(&vm.id).cloned().unwrap_or_default();
        let details = self.vm_view.details.clone();

        let metrics = |ui: &mut Ui, width: f32| {
            let columns = if width > 520.0 { 2 } else { 1 };
            let tile = (width - 12.0 * (columns - 1) as f32) / columns as f32;
            ui.spacing_mut().item_spacing = egui::vec2(12.0, 12.0);
            let running = vm.state == VmState::Running;
            let cells: Vec<Box<dyn Fn(&mut Ui)>> = vec![
                Box::new(|ui| {
                    metric(ui, &p, tile, icons::CPU, &t!("CPU  ·  {processor_count} virtual processors", processor_count = vm.processor_count), |ui| {
                        ui.horizontal(|ui| {
                            let text = if running { format!("{}%", vm.cpu_usage) } else { "—".to_owned() };
                            ui.label(RichText::new(text).size(22.0).strong());
                            widgets::sparkline(ui, &p, &history, egui::vec2(ui.available_width(), 30.0), p.running);
                        });
                    });
                }),
                Box::new(|ui| {
                    metric(ui, &p, tile, icons::MEMORY, if vm.dynamic_memory { t!("Memory  ·  dynamic") } else { t!("Memory  ·  static") }, |ui| {
                        if vm.state.is_active() {
                            // What the guest wants now, out of what it has.
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(RichText::new(fmt_gb_steps(vm.memory_demand)).size(22.0).strong());
                                ui.label(RichText::new(format!("/ {}", fmt_gb_steps(vm.memory_assigned))).size(22.0).color(p.text_dim));
                            })
                            .response
                            .on_hover_text(t!(
                                "In demand: {demand}\nAssigned: {assigned}",
                                demand = fmt_bytes(vm.memory_demand),
                                assigned = fmt_bytes(vm.memory_assigned)
                            ));
                            let demand = vm.memory_demand as f32 / vm.memory_assigned.max(1) as f32;
                            ui.horizontal(|ui| {
                                widgets::meter(ui, &p, demand, 120.0, if demand > 0.9 { p.warn } else { p.accent });
                                ui.label(RichText::new(t!("in demand / assigned")).size(12.0).color(p.text_dim));
                            });
                        } else {
                            ui.label(RichText::new(fmt_gb_steps(vm.memory_startup)).size(22.0).strong());
                            ui.label(RichText::new(t!("assigned at startup")).size(12.0).color(p.text_dim));
                        }
                    });
                }),
                Box::new(|ui| {
                    metric(ui, &p, tile, icons::CLOCK, t!("Uptime"), |ui| {
                        let text = if vm.state.is_active() { fmt_duration(vm.uptime_secs) } else { "—".to_owned() };
                        ui.label(RichText::new(text).size(22.0).strong());
                        let heartbeat = match vm.heartbeat.as_str() {
                            "" => String::new(),
                            h if h.starts_with("Ok") => t!("Guest is responding").to_owned(),
                            "NoContact" => t!("No contact with the guest").to_owned(),
                            "LostCommunication" => t!("Lost contact with the guest").to_owned(),
                            other => other.to_owned(),
                        };
                        ui.label(RichText::new(heartbeat).size(12.0).color(p.text_dim));
                    });
                }),
                Box::new(|ui| {
                    metric(ui, &p, tile, icons::GLOBE_SIMPLE, t!("Network"), |ui| {
                        if vm.ip_addresses.is_empty() {
                            ui.label(RichText::new("—").size(22.0).strong());
                            ui.label(RichText::new(t!("No address reported")).size(12.0).color(p.text_dim));
                        } else {
                            let v4: Vec<&String> = vm.ip_addresses.iter().filter(|a| !a.contains(':')).collect();
                            let primary = v4.first().copied().unwrap_or(&vm.ip_addresses[0]);
                            ui.add(egui::Label::new(RichText::new(primary).size(18.0).strong()).selectable(true));
                            let others = vm.ip_addresses.len() - 1;
                            let text = if others == 0 { t!("Guest IP address").to_owned() } else { t!("and {others} more", others = others) };
                            ui.label(RichText::new(text).size(12.0).color(p.text_dim))
                                .on_hover_text(vm.ip_addresses.join("\n"));
                        }
                    });
                }),
            ];
            for row in cells.chunks(columns) {
                ui.horizontal_top(|ui| {
                    for cell in row {
                        cell(ui);
                    }
                });
            }
        };

        if wide {
            ui.horizontal_top(|ui| {
                self.screen_card(ui, vm, screen_width);
                ui.add_space(4.0);
                let width = ui.available_width();
                ui.vertical(|ui| metrics(ui, width));
            });
        } else {
            self.screen_card(ui, vm, screen_width);
            ui.add_space(4.0);
            let width = ui.available_width();
            metrics(ui, width);
        }
        ui.add_space(12.0);

        // The disc with the answers for an unattended installation holds a
        // password: it should go once it has done its job.
        if let Some(details) = &details
            && details.dvds.iter().any(|dvd| crate::media::is_setup_disc(&dvd.path))
        {
            widgets::card_frame(&p).fill(p.tint(p.accent)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icons::DISC).size(20.0).color(p.accent));
                    let remove = ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let remove = ui
                            .add_enabled(!busy, egui::Button::new(t!("Remove setup disc")))
                            .on_hover_text(t!("Takes the disc out of the virtual machine and deletes its file"))
                            .clicked();
                        ui.with_layout(Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| {
                            ui.add(egui::Label::new(t!("The setup disc with the answers for the installation is still attached. Remove it once the operating system is installed and you have signed in.")).wrap());
                        });
                        remove
                    });
                    if remove.inner {
                        self.cmds.push(Cmd::Run(Action::RemoveSetupDisc { id: vm.id.clone(), name: vm.name.clone() }));
                    }
                });
            });
            ui.add_space(12.0);
        }

        let mut open_location = None;
        widgets::section(ui, &p, icons::INFO, t!("Details"), |ui| {
            egui::Grid::new("vm_details").num_columns(2).spacing([24.0, 7.0]).show(ui, |ui| {
                widgets::kv(ui, &p, t!("Full name"), &vm.name);
                widgets::kv(ui, &p, t!("Generation"), vm.generation.to_string());
                widgets::kv(ui, &p, t!("Configuration version"), &vm.version);
                if vm.created > 0 {
                    widgets::kv(ui, &p, t!("Created"), format!("{}  ({})", fmt_time(vm.created), fmt_relative(vm.created)));
                }
                if let Some(details) = &details {
                    let disk_total: u64 = details.disks.iter().filter_map(|d| d.vhd.as_ref()).map(|v| v.file_size).sum();
                    widgets::kv(
                        ui,
                        &p,
                        t!("Storage"),
                        t!("{count} disk(s), {size} on the host", count = details.disks.len(), size = fmt_bytes(disk_total)),
                    );
                    widgets::kv(ui, &p, t!("Checkpoints"), details.checkpoints.len().to_string());
                    if !details.gpu.adapters.is_empty() {
                        widgets::kv(ui, &p, t!("GPU acceleration"), RichText::new(t!("Enabled")).color(p.running));
                    }
                    ui.label(RichText::new(t!("Location")).color(p.text_dim));
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(&details.path).wrap().selectable(true));
                        if widgets::icon_button(ui, icons::FOLDER_OPEN, t!("Open in File Explorer")).clicked() {
                            open_location = Some(details.path.clone());
                        }
                    });
                    ui.end_row();
                }
                if !vm.notes.is_empty() {
                    widgets::kv(ui, &p, t!("Notes"), &vm.notes);
                }
            });
        });
        if let Some(path) = open_location {
            self.cmds.push(Cmd::Run(Action::OpenPath { path }));
        }
    }

    // -- Settings -----------------------------------------------------------

    fn tab_settings(&mut self, ui: &mut Ui, vm: &VmSummary, busy: bool) {
        let p = self.palette;
        let Some(details) = self.vm_view.details.clone() else { return };
        let off = vm.state == VmState::Off;
        let id = vm.id.clone();
        let host_cpus = self.host.as_ref().map(|h| h.logical_processors).filter(|n| *n > 0).unwrap_or(64);
        let host_memory = self.host.as_ref().map(|h| h.memory_capacity).filter(|n| *n > 0).unwrap_or(1024 * GB);
        let max_gb = (host_memory / GB).max(1) as f64;
        let mut cmds = Vec::new();
        widgets::cap_width(ui, 820.0);
        ui.spacing_mut().item_spacing.y = 10.0;

        if !self.settings.advanced {
            self.settings_basics(ui, vm, busy, host_cpus, max_gb);
            return;
        }

        // Processor
        widgets::section(ui, &p, icons::CPU, t!("Processor"), |ui| {
            let draft = &mut self.vm_view.processor;
            egui::Grid::new("cpu").num_columns(2).spacing([24.0, 8.0]).show(ui, |ui| {
                ui.label(t!("Virtual processors"));
                ui.horizontal(|ui| {
                    ui.add_enabled(off, egui::DragValue::new(&mut draft.value.count).range(1..=host_cpus).speed(0.1));
                    ui.label(RichText::new(t!("of {host_cpus} logical processors", host_cpus = host_cpus)).color(p.text_dim));
                    requires_off(ui, &p, off);
                });
                ui.end_row();

                ui.label(t!("Nested virtualization"));
                ui.horizontal(|ui| {
                    ui.add_enabled(off, egui::Checkbox::new(&mut draft.value.nested_virtualization, t!("Let the guest run its own hypervisor")));
                    requires_off(ui, &p, off);
                });
                ui.end_row();

                ui.label(t!("Reserve"));
                ui.add(egui::DragValue::new(&mut draft.value.reserve).range(0..=100).suffix(" %"))
                    .on_hover_text(t!("Share of the virtual processors guaranteed to this virtual machine."));
                ui.end_row();

                ui.label(t!("Limit"));
                ui.add(egui::DragValue::new(&mut draft.value.maximum).range(1..=100).suffix(" %"))
                    .on_hover_text(t!("Largest share of the virtual processors this virtual machine may use."));
                ui.end_row();

                ui.label(t!("Relative weight"));
                ui.add(egui::DragValue::new(&mut draft.value.relative_weight).range(1..=10000))
                    .on_hover_text(t!("Priority against other virtual machines when processors are contended."));
                ui.end_row();

                ui.label(t!("Compatibility"));
                ui.horizontal(|ui| {
                    ui.add_enabled(off, egui::Checkbox::new(&mut draft.value.compatibility_for_migration, t!("Hide newer processor features (for moving between hosts)")));
                    requires_off(ui, &p, off);
                });
                ui.end_row();
            });
            if draft.value.reserve > draft.value.maximum {
                draft.value.reserve = draft.value.maximum;
            }
            let (apply, revert) = apply_bar(ui, &p, draft.dirty(), busy);
            if apply {
                cmds.push(Cmd::Run(Action::SetProcessor { id: id.clone(), settings: draft.value.clone() }));
            }
            if revert {
                draft.revert();
            }
        });

        // Memory
        widgets::section(ui, &p, icons::MEMORY, t!("Memory"), |ui| {
            let draft = &mut self.vm_view.memory;
            egui::Grid::new("memory").num_columns(2).spacing([24.0, 8.0]).show(ui, |ui| {
                ui.label(t!("Startup memory"));
                ui.horizontal(|ui| {
                    widgets::size_gb(ui, &mut draft.value.startup, 0.03125..=max_gb);
                    if !off && !draft.value.dynamic {
                        ui.label(RichText::new(t!("applied live when the guest supports it")).size(12.0).color(p.text_dim));
                    }
                });
                ui.end_row();

                ui.label(t!("Dynamic memory"));
                ui.horizontal(|ui| {
                    ui.add_enabled(off, egui::Checkbox::new(&mut draft.value.dynamic, t!("Let Hyper-V adjust memory to demand")));
                    requires_off(ui, &p, off);
                });
                ui.end_row();

                if draft.value.dynamic {
                    ui.label(t!("Minimum"));
                    widgets::size_gb(ui, &mut draft.value.minimum, 0.03125..=max_gb);
                    ui.end_row();
                    ui.label(t!("Maximum"));
                    widgets::size_gb(ui, &mut draft.value.maximum, 0.03125..=12288.0);
                    ui.end_row();
                    ui.label(t!("Buffer"));
                    ui.add(egui::DragValue::new(&mut draft.value.buffer).range(5..=2000).suffix(" %"))
                        .on_hover_text(t!("Extra memory kept ready beyond what the guest currently demands."));
                    ui.end_row();
                }

                ui.label(t!("Memory weight"));
                ui.add(egui::Slider::new(&mut draft.value.priority, 0..=100))
                    .on_hover_text(t!("Priority against other virtual machines when memory is short."));
                ui.end_row();
            });
            if draft.value.dynamic {
                // Keep minimum <= startup <= maximum, which Hyper-V requires.
                draft.value.minimum = draft.value.minimum.clamp(32 * MB, draft.value.startup.max(32 * MB));
                draft.value.maximum = draft.value.maximum.max(draft.value.startup);
            }
            if !vm.dynamic_memory && !details.gpu.adapters.is_empty() && draft.value.dynamic {
                widgets::warning(ui, &p, t!("GPU acceleration is enabled for this virtual machine; static memory is recommended."));
            }
            let (apply, revert) = apply_bar(ui, &p, draft.dirty(), busy);
            if apply {
                cmds.push(Cmd::Run(Action::SetMemory { id: id.clone(), settings: draft.value.clone() }));
            }
            if revert {
                draft.revert();
            }
        });

        // Firmware
        widgets::section(ui, &p, icons::CIRCUITRY, t!("Firmware and security"), |ui| {
            if details.generation == 2 {
                let draft = &mut self.vm_view.secure_boot;
                ui.horizontal(|ui| {
                    ui.add_enabled(off, egui::Checkbox::new(&mut draft.value.0, t!("Secure Boot")));
                    ui.add_enabled_ui(off && draft.value.0, |ui| {
                        let label = |t: &str| match t {
                            "MicrosoftWindows" => "Microsoft Windows",
                            "MicrosoftUEFICertificateAuthority" => t!("Microsoft UEFI Certificate Authority (Linux)"),
                            "OpenSourceShieldedVM" => "Open Source Shielded VM",
                            _ => "Microsoft Windows",
                        };
                        egui::ComboBox::from_id_salt("secure_boot_template")
                            .width(300.0)
                            .selected_text(label(&draft.value.1))
                            .show_ui(ui, |ui| {
                                for template in ["MicrosoftWindows", "MicrosoftUEFICertificateAuthority", "OpenSourceShieldedVM"] {
                                    ui.selectable_value(&mut draft.value.1, template.to_owned(), label(template));
                                }
                            });
                    });
                    requires_off(ui, &p, off);
                });
                let (apply, revert) = apply_bar(ui, &p, draft.dirty(), busy);
                if apply {
                    cmds.push(Cmd::Run(Action::SetSecureBoot { id: id.clone(), enabled: draft.value.0, template: draft.value.1.clone() }));
                }
                if revert {
                    draft.revert();
                }

                ui.horizontal(|ui| {
                    let mut tpm = details.security.tpm_enabled;
                    if ui
                        .add_enabled(off && !busy, egui::Checkbox::new(&mut tpm, t!("Trusted Platform Module (TPM 2.0)")))
                        .on_hover_text(t!("Required by Windows 11 and by BitLocker in the guest."))
                        .changed()
                    {
                        cmds.push(Cmd::Run(Action::SetTpm { id: id.clone(), enabled: tpm }));
                    }
                    requires_off(ui, &p, off);
                });
            } else {
                widgets::hint(ui, &p, t!("Generation 1 virtual machines use a legacy BIOS: Secure Boot and TPM are not available."));
            }

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(t!("Boot order")).strong());
                requires_off(ui, &p, off);
            });
            let count = details.firmware.boot_order.len();
            for (index, entry) in details.firmware.boot_order.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}.", index + 1)).color(p.text_dim));
                    let icon = match entry.kind.as_str() {
                        "Network" | "LegacyNetworkAdapter" => icons::NETWORK,
                        "File" => icons::FILE,
                        "CD" => icons::DISC,
                        _ if entry.description.starts_with("DVD") => icons::DISC,
                        _ => icons::HARD_DRIVE,
                    };
                    ui.label(RichText::new(icon).color(p.text_dim));
                    ui.label(&entry.description);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut swap = None;
                        if ui.add_enabled(off && !busy && index + 1 < count, egui::Button::new(icons::ARROW_DOWN).small()).on_hover_text(t!("Move down")).clicked() {
                            swap = Some((index, index + 1));
                        }
                        if ui.add_enabled(off && !busy && index > 0, egui::Button::new(icons::ARROW_UP).small()).on_hover_text(t!("Move up")).clicked() {
                            swap = Some((index, index - 1));
                        }
                        if let Some((a, b)) = swap {
                            let mut order: Vec<usize> = (0..count).collect();
                            order.swap(a, b);
                            cmds.push(Cmd::Run(Action::SetBootOrder { id: id.clone(), order }));
                        }
                    });
                });
            }
        });

        // Automation
        widgets::section(ui, &p, icons::ROBOT, t!("Automatic actions and checkpoints"), |ui| {
            let draft = &mut self.vm_view.general;
            egui::Grid::new("general").num_columns(2).spacing([24.0, 8.0]).show(ui, |ui| {
                ui.label(t!("When this computer starts"));
                ui.horizontal(|ui| {
                    let label = |v: &str| match v {
                        "Nothing" => t!("Do nothing"),
                        "Start" => t!("Always start this virtual machine"),
                        _ => t!("Start it if it was running"),
                    };
                    egui::ComboBox::from_id_salt("start_action").width(250.0).selected_text(label(&draft.value.automatic_start_action)).show_ui(ui, |ui| {
                        for value in ["Nothing", "StartIfRunning", "Start"] {
                            ui.selectable_value(&mut draft.value.automatic_start_action, value.to_owned(), label(value));
                        }
                    });
                    if draft.value.automatic_start_action != "Nothing" {
                        ui.add(egui::DragValue::new(&mut draft.value.automatic_start_delay).range(0..=86400).suffix(t!(" s delay")));
                    }
                });
                ui.end_row();

                ui.label(t!("When this computer shuts down"));
                let label = |v: &str| match v {
                    "TurnOff" => t!("Turn the virtual machine off"),
                    "ShutDown" => t!("Shut down the guest operating system"),
                    _ => t!("Save the virtual machine state"),
                };
                egui::ComboBox::from_id_salt("stop_action").width(250.0).selected_text(label(&draft.value.automatic_stop_action)).show_ui(ui, |ui| {
                    for value in ["Save", "ShutDown", "TurnOff"] {
                        ui.selectable_value(&mut draft.value.automatic_stop_action, value.to_owned(), label(value));
                    }
                });
                ui.end_row();

                ui.label(t!("Checkpoints"));
                let label = |v: &str| match v {
                    "Disabled" => t!("Disabled"),
                    "ProductionOnly" => t!("Production only"),
                    "Standard" => t!("Standard (includes memory)"),
                    _ => t!("Production (falls back to standard)"),
                };
                egui::ComboBox::from_id_salt("checkpoint_type").width(250.0).selected_text(label(&draft.value.checkpoint_type)).show_ui(ui, |ui| {
                    for value in ["Production", "ProductionOnly", "Standard", "Disabled"] {
                        ui.selectable_value(&mut draft.value.checkpoint_type, value.to_owned(), label(value));
                    }
                });
                ui.end_row();

                ui.label("");
                ui.checkbox(&mut draft.value.automatic_checkpoints, t!("Take a checkpoint automatically each time it starts"));
                ui.end_row();

                ui.label(t!("Notes"));
                ui.add(egui::TextEdit::multiline(&mut draft.value.notes).desired_rows(2).desired_width(420.0));
                ui.end_row();
            });
            let (apply, revert) = apply_bar(ui, &p, draft.dirty(), busy);
            if apply {
                cmds.push(Cmd::Run(Action::SetGeneral { id: id.clone(), settings: draft.value.clone() }));
            }
            if revert {
                draft.revert();
            }
        });

        // Integration services
        widgets::section(ui, &p, icons::PLUGS_CONNECTED, t!("Integration services"), |ui| {
            widgets::hint(ui, &p, t!("Services Hyper-V offers to the guest operating system."));
            for service in &details.integration_services {
                ui.horizontal(|ui| {
                    let mut enabled = service.enabled;
                    if ui.add_enabled(!busy, egui::Checkbox::new(&mut enabled, &service.name)).changed() {
                        cmds.push(Cmd::Run(Action::SetIntegrationService {
                            id: id.clone(),
                            service_id: service.id.clone(),
                            service_name: service.name.clone(),
                            enabled,
                        }));
                    }
                    if service.enabled && !service.status.is_empty() && vm.state.is_active() {
                        ui.label(RichText::new(&service.status).size(12.0).color(p.text_dim));
                    }
                });
            }
        });
        self.cmds.extend(cmds);
    }

    /// The Settings tab outside advanced mode: only what most people ever
    /// change.
    fn settings_basics(&mut self, ui: &mut Ui, vm: &VmSummary, busy: bool, host_cpus: u32, max_gb: f64) {
        let p = self.palette;
        let off = vm.state == VmState::Off;
        let id = vm.id.clone();
        let mut cmds = Vec::new();
        widgets::section(ui, &p, icons::SLIDERS_HORIZONTAL, t!("Basics"), |ui| {
            let view = &mut self.vm_view;
            egui::Grid::new("basics").num_columns(2).spacing([24.0, 10.0]).show(ui, |ui| {
                ui.label(t!("Processors"));
                ui.horizontal(|ui| {
                    ui.add_enabled(off, egui::Slider::new(&mut view.processor.value.count, 1..=host_cpus));
                    ui.label(RichText::new(t!("of {count}", count = host_cpus)).color(p.text_dim));
                    requires_off(ui, &p, off);
                });
                ui.end_row();

                ui.label(t!("Memory"));
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        widgets::size_gb(ui, &mut view.memory.value.startup, 0.5..=max_gb);
                        ui.add_enabled(off, egui::Checkbox::new(&mut view.memory.value.dynamic, t!("Use only what is needed")))
                            .on_hover_text(t!("Dynamic memory: the virtual machine starts with this much and Hyper-V gives or takes memory as it is used."));
                        requires_off(ui, &p, off);
                    });
                    if view.memory.value.dynamic {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(t!("up to")).color(p.text_dim));
                            let most = max_gb.max(view.memory.value.maximum as f64 / GB as f64);
                            widgets::size_gb(ui, &mut view.memory.value.maximum, 0.5..=most);
                        });
                    }
                });
                ui.end_row();

                ui.label(t!("Notes"));
                ui.add(egui::TextEdit::multiline(&mut view.general.value.notes).desired_rows(2).desired_width(420.0));
                ui.end_row();
            });
            if view.memory.value.dynamic {
                // Keep minimum <= startup <= maximum, which Hyper-V requires.
                view.memory.value.minimum = view.memory.value.minimum.clamp(32 * MB, view.memory.value.startup.max(32 * MB));
                view.memory.value.maximum = view.memory.value.maximum.max(view.memory.value.startup);
            }
            let dirty = view.processor.dirty() || view.memory.dirty() || view.general.dirty();
            let (apply, revert) = apply_bar(ui, &p, dirty, busy);
            if apply {
                if view.processor.dirty() {
                    cmds.push(Cmd::Run(Action::SetProcessor { id: id.clone(), settings: view.processor.value.clone() }));
                }
                if view.memory.dirty() {
                    cmds.push(Cmd::Run(Action::SetMemory { id: id.clone(), settings: view.memory.value.clone() }));
                }
                if view.general.dirty() {
                    cmds.push(Cmd::Run(Action::SetGeneral { id: id.clone(), settings: view.general.value.clone() }));
                }
            }
            if revert {
                view.processor.revert();
                view.memory.revert();
                view.general.revert();
            }
        });

        widgets::card(ui, &p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(icons::FADERS).size(18.0).color(p.text_dim));
                let show = ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let show = ui.button(t!("Show all settings")).on_hover_text(t!("Switches the application to Advanced")).clicked();
                    ui.with_layout(Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| {
                        ui.add(egui::Label::new(RichText::new(t!("Processor limits, firmware and Secure Boot, the boot order, automatic start and stop, checkpoints and integration services are in Advanced.")).color(p.text_dim)).wrap());
                    });
                    show
                });
                if show.inner {
                    cmds.push(Cmd::SetAdvanced(true));
                }
            });
        });
        self.cmds.extend(cmds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_shown_in_half_gb_steps() {
        assert_eq!(fmt_gb_steps(4 * GB), "4 GB");
        assert_eq!(fmt_gb_steps(2 * GB + 512 * MB), "2.5 GB");
        // 2.2 GB is nearer 2, 2.3 GB nearer 2.5.
        assert_eq!(fmt_gb_steps(2 * GB + 205 * MB), "2 GB");
        assert_eq!(fmt_gb_steps(2 * GB + 300 * MB), "2.5 GB");
        assert_eq!(fmt_gb_steps(3 * GB + 800 * MB), "4 GB");
        // Never "0 GB" for something that is using memory.
        assert_eq!(fmt_gb_steps(100 * MB), "0.5 GB");
        assert_eq!(fmt_gb_steps(0), "0 GB");
        assert_eq!(fmt_gb_steps(16 * GB), "16 GB");
    }
}
