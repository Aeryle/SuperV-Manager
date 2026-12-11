//! Central view for a folder: its sub-folders and virtual machines as cards.

use super::dialogs::Dialog;
use super::theme::Palette;
use super::{App, Cmd, Selection, widgets};
use crate::backend::Action;
use crate::folders::{self, Folder};
use crate::model::{VmState, VmSummary};
use crate::util::{fmt_bytes, fmt_duration};
use eframe::egui::{self, Align, CornerRadius, Layout, RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder};
use egui_phosphor::regular as icons;
use std::collections::VecDeque;

const CARD_HEIGHT: f32 = 138.0;
const CARD_MIN_WIDTH: f32 = 250.0;
const GAP: f32 = 12.0;

/// Allocates a clickable card and runs `content` inside it.
fn card_button(
    ui: &mut Ui,
    p: &Palette,
    width: f32,
    content: impl FnOnce(&mut Ui),
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, CARD_HEIGHT), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if response.hovered() { p.card_hover } else { p.card };
        let stroke = if response.hovered() { p.accent.gamma_multiply(0.6) } else { p.stroke };
        ui.painter().rect(rect, CornerRadius::same(10), fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
        let mut inner = ui.new_child(
            UiBuilder::new()
                .max_rect(rect.shrink2(egui::vec2(14.0, 12.0)))
                .layout(Layout::top_down(Align::Min)),
        );
        // Text must not swallow the click meant for the card.
        inner.style_mut().interaction.selectable_labels = false;
        inner.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
        inner.set_clip_rect(rect.intersect(ui.clip_rect()));
        content(&mut inner);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn folder_card(ui: &mut Ui, p: &Palette, width: f32, folder: &Folder, vms: &[VmSummary]) -> egui::Response {
    let inside = super::vms_in_folder(vms, &folder.path);
    let active = inside.iter().filter(|v| v.state.is_active()).count();
    card_button(ui, p, width, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(icons::FOLDER).size(26.0).color(p.paused));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(egui::Label::new(RichText::new(folders::folder_leaf(&folder.path)).size(15.0).strong()).truncate());
                let count = inside.len();
                let noun = if count == 1 { t!("virtual machine") } else { t!("virtual machines") };
                ui.label(RichText::new(format!("{count} {noun}")).size(12.5).color(p.text_dim));
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            // One dot per VM gives an at-a-glance view of the folder.
            for vm in inside.iter().take(14) {
                let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(9.0), Sense::hover());
                let color = p.state(vm.state);
                if vm.state.is_active() {
                    ui.painter().circle_filled(rect.center(), 4.0, color);
                } else {
                    ui.painter().circle_stroke(rect.center(), 3.5, Stroke::new(1.3, color));
                }
            }
            if inside.len() > 14 {
                ui.label(RichText::new(format!("+{}", inside.len() - 14)).size(11.5).color(p.text_dim));
            }
        });
        ui.add_space(2.0);
        let summary = if active > 0 { t!("{active} running", active = active) } else { t!("None running").to_owned() };
        let color = if active > 0 { p.running } else { p.text_dim };
        ui.label(RichText::new(summary).size(12.5).color(color));
    })
}

fn vm_card(
    ui: &mut Ui,
    p: &Palette,
    width: f32,
    vm: &VmSummary,
    history: Option<&VecDeque<f32>>,
    busy: bool,
    cmds: &mut Vec<Cmd>,
) -> egui::Response {
    card_button(ui, p, width, |ui| {
        ui.horizontal(|ui| {
            let icon = if vm.state.is_active() { icons::DESKTOP } else { icons::MONITOR };
            ui.label(RichText::new(icon).size(20.0).color(p.state(vm.state)));
            // Quick power button on the right; the name takes what is left.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if busy {
                    ui.add(egui::Spinner::new().size(16.0));
                } else if vm.state.can_start() {
                    if widgets::icon_button(ui, icons::PLAY, t!("Start")).clicked() {
                        cmds.push(Cmd::Run(Action::Start { id: vm.id.clone(), name: vm.name.clone() }));
                    }
                } else if vm.state.can_resume() {
                    if widgets::icon_button(ui, icons::PLAY, t!("Resume")).clicked() {
                        cmds.push(Cmd::Run(Action::Resume { id: vm.id.clone(), name: vm.name.clone() }));
                    }
                } else if vm.state.can_shut_down() && widgets::icon_button(ui, icons::POWER, t!("Shut down")).clicked() {
                    cmds.push(Cmd::Run(Action::ShutDown { id: vm.id.clone(), name: vm.name.clone() }));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(folders::leaf(&vm.name)).size(15.0).strong()).truncate());
                });
            });
        });
        ui.horizontal(|ui| {
            let label = if busy && !vm.state.is_transitional() { t!("Working") } else { vm.state.label() };
            let color = if busy { p.busy } else { p.state(vm.state) };
            widgets::badge(ui, p, label, color);
            ui.label(RichText::new(t!("Gen {generation}", generation = vm.generation)).size(12.0).color(p.text_dim));
        });
        ui.add_space(2.0);
        if vm.state == VmState::Running {
            if let Some(samples) = history {
                widgets::sparkline(ui, p, samples, egui::vec2(ui.available_width(), 24.0), p.running);
            }
            ui.label(
                RichText::new(t!("{cpu_usage}% CPU   ·   {size}   ·   up {time}", cpu_usage = vm.cpu_usage, size = fmt_bytes(vm.memory_assigned), time = fmt_duration(vm.uptime_secs)))
                .size(12.0)
                .color(p.text_dim),
            );
        } else {
            ui.add_space(8.0);
            ui.label(
                RichText::new(t!("{processor_count} vCPU   ·   {size} memory", processor_count = vm.processor_count, size = fmt_bytes(vm.memory_startup)))
                .size(12.5)
                .color(p.text_dim),
            );
            if !vm.notes.is_empty() {
                ui.add(egui::Label::new(RichText::new(&vm.notes).size(12.0).color(p.text_dim)).truncate());
            }
        }
    })
}

/// A compact figure with a caption, used on the top-level overview.
fn stat_tile(ui: &mut Ui, p: &Palette, width: f32, icon: &str, value: &str, caption: &str, fraction: Option<f32>) {
    widgets::card_frame(p).show(ui, |ui| {
        ui.set_width(width - 30.0);
        ui.set_height(46.0);
        ui.spacing_mut().item_spacing = egui::vec2(10.0, 4.0);
        ui.horizontal_centered(|ui| {
            ui.label(RichText::new(icon).size(24.0).color(p.accent));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(value).size(17.0).strong());
                ui.label(RichText::new(caption).size(12.0).color(p.text_dim));
                if let Some(fraction) = fraction {
                    ui.add_space(3.0);
                    widgets::meter(ui, p, fraction, ui.available_width().min(220.0), p.accent);
                }
            });
        });
    });
}

impl App {
    pub(super) fn folder_view(&mut self, ui: &mut Ui, path: &str) {
        let p = self.palette;
        let tree = self.folder_tree();
        let Some(folder) = tree.find(path).cloned() else {
            // The folder disappeared (its last VM was moved or deleted).
            self.selection = Selection::Folder(folders::parent(path));
            return;
        };
        let inside: Vec<VmSummary> = super::vms_in_folder(&self.vms, path).into_iter().cloned().collect();
        let mut cmds = Vec::new();

        self.breadcrumbs(ui, path, None);
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let title = if path.is_empty() { t!("All virtual machines") } else { folders::folder_leaf(path) };
            ui.label(RichText::new(title).size(22.0).strong());
            let active = inside.iter().filter(|v| v.state.is_active()).count();
            ui.label(RichText::new(t!("{count} VMs  ·  {active} running", count = inside.len(), active = active)).color(p.text_dim));

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button(RichText::new(icons::DOTS_THREE).size(16.0), |ui| {
                    super::sidebar::folder_menu(ui, &self.vms, path, &mut cmds);
                });
                if ui.button(widgets::icon_text(icons::FOLDER_PLUS, t!("New folder"))).clicked() {
                    cmds.push(Cmd::Dialog(Dialog::new_folder(path)));
                }
                if ui.button(widgets::icon_text(icons::PLUS, t!("New VM here"))).clicked() {
                    cmds.push(Cmd::NewVm(path.to_owned()));
                }
            });
        });
        // Switches that only this folder (or one above it) may use.
        let scoped: Vec<&crate::model::VSwitch> = self
            .switches
            .iter()
            .filter(|switch| !switch.folder().is_empty() && switch.usable_in(path))
            .collect();
        if !scoped.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(widgets::icon_text(icons::SHARE_NETWORK, t!("Folder switches"))).size(12.5).color(p.text_dim));
                for switch in scoped {
                    let folder = switch.folder();
                    let (kind, description) = super::dialogs::switch_purpose(switch);
                    let text = if folder == path { switch.name.clone() } else { t!("{name}  (from {folder})", name = switch.name, folder = folder) };
                    let hover = t!(
                        "{kind}. {description}\nOnly virtual machines in {folder}, or in a folder inside it, can use this switch.",
                        kind = kind,
                        description = description,
                        folder = folder
                    );
                    if widgets::tag(ui, &p, &text, p.warn).on_hover_text(hover).interact(egui::Sense::click()).clicked() {
                        cmds.push(Cmd::Dialog(Dialog::switches()));
                    }
                }
            });
        }
        ui.add_space(8.0);

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let width = ui.available_width();
            let columns = ((width + GAP) / (CARD_MIN_WIDTH + GAP)).floor().max(1.0) as usize;
            let card_width = (width - GAP * (columns - 1) as f32) / columns as f32;
            ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);

            if path.is_empty()
                && let Some(host) = self.host.clone().filter(|h| h.accessible)
            {
                let tiles = columns.min(3);
                let tile_width = (width - GAP * (tiles - 1) as f32) / tiles as f32;
                let active = self.vms.iter().filter(|v| v.state.is_active()).count();
                let assigned: u64 = self.vms.iter().map(|v| v.memory_assigned).sum();
                let vcpus: u32 = self.vms.iter().filter(|v| v.state.is_active()).map(|v| v.processor_count).sum();
                ui.horizontal_top(|ui| {
                    stat_tile(ui, &p, tile_width, icons::PLAY_CIRCLE, &format!("{active} of {}", self.vms.len()), t!("virtual machines running"), None);
                    if tiles > 1 {
                        stat_tile(
                            ui,
                            &p,
                            tile_width,
                            icons::MEMORY,
                            &format!("{} of {}", fmt_bytes(assigned), fmt_bytes(host.memory_capacity)),
                            t!("memory assigned to virtual machines"),
                            Some(assigned as f32 / host.memory_capacity.max(1) as f32),
                        );
                    }
                    if tiles > 2 {
                        stat_tile(
                            ui,
                            &p,
                            tile_width,
                            icons::CPU,
                            &format!("{vcpus} vCPUs"),
                            &t!("in use across {logical_processors} logical processors", logical_processors = host.logical_processors),
                            None,
                        );
                    }
                });
            }

            if folder.children.is_empty() && folder.vms.is_empty() {
                if self.vms.is_empty() && path.is_empty() {
                    widgets::empty_state(ui, &p, icons::CUBE, t!("No virtual machines yet"), t!("Create one to get started, or import an existing virtual machine."));
                    ui.vertical_centered(|ui| {
                        if widgets::primary_button(ui, &p, widgets::icon_text(icons::PLUS, t!("New virtual machine"))).clicked() {
                            cmds.push(Cmd::NewVm(path.to_owned()));
                        }
                    });
                } else {
                    widgets::empty_state(ui, &p, icons::FOLDER_DASHED, t!("This folder is empty"), t!("Create a virtual machine here, or drag one onto this folder in the list on the left."));
                }
                return;
            }

            // Folders first, then the VMs that live directly in this folder.
            enum Item<'a> {
                Folder(&'a Folder),
                Vm(&'a VmSummary),
            }
            let mut items: Vec<Item<'_>> = folder.children.values().map(Item::Folder).collect();
            items.extend(folder.vms.iter().map(|&i| Item::Vm(&self.vms[i])));

            for chunk in items.chunks(columns) {
                ui.horizontal_top(|ui| {
                    for item in chunk {
                        match item {
                            Item::Folder(child) => {
                                let response = folder_card(ui, &p, card_width, child, &self.vms);
                                if response.clicked() {
                                    cmds.push(Cmd::Select(Selection::Folder(child.path.clone())));
                                }
                                response.context_menu(|ui| super::sidebar::folder_menu(ui, &self.vms, &child.path, &mut cmds));
                            }
                            Item::Vm(vm) => {
                                let busy = self.vm_busy(&vm.id);
                                let response = vm_card(ui, &p, card_width, vm, self.history.get(&vm.id), busy, &mut cmds);
                                if response.clicked() {
                                    cmds.push(Cmd::Select(Selection::Vm(vm.id.clone())));
                                }
                                response.context_menu(|ui| App::vm_menu(ui, &p, vm, busy, &mut cmds));
                            }
                        }
                    }
                });
            }
            ui.add_space(8.0);
        });
        self.cmds.extend(cmds);
    }
}
