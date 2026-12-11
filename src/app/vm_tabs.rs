//! Remaining VM tabs: storage, network, checkpoints, files and advanced.

use super::dialogs::Dialog;
use super::theme::Palette;
use super::vm_view::apply_bar;
use super::{App, Cmd, ISO_EXTENSIONS, PickKind, PickTarget, VHD_EXTENSIONS, widgets};
use crate::backend::Action;
use crate::folders;
use crate::model::*;
use crate::util::{file_name, fmt_bytes, fmt_mac, fmt_relative, fmt_time, join_path, parent_dir};
use eframe::egui::{self, Align, Layout, RichText, Ui};
use egui_phosphor::regular as icons;

fn row_frame(p: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(if p.dark { p.bg } else { p.panel })
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(12, 9))
}

/// Lays out checkpoints as a tree: `(depth, checkpoint)` in display order.
/// Checkpoints whose parent is unknown are treated as roots.
pub(super) fn checkpoint_rows(checkpoints: &[Checkpoint]) -> Vec<(usize, &Checkpoint)> {
    fn visit<'a>(all: &'a [Checkpoint], parent: &str, depth: usize, out: &mut Vec<(usize, &'a Checkpoint)>) {
        let mut children: Vec<&Checkpoint> = all.iter().filter(|c| c.parent_id == parent).collect();
        children.sort_by_key(|c| c.created);
        for child in children {
            // Guards against malformed data forming a cycle.
            if out.iter().any(|(_, seen)| seen.id == child.id) {
                continue;
            }
            out.push((depth, child));
            visit(all, &child.id, depth + 1, out);
        }
    }
    let mut out = Vec::new();
    let mut roots: Vec<&Checkpoint> = checkpoints
        .iter()
        .filter(|c| c.parent_id.is_empty() || !checkpoints.iter().any(|o| o.id == c.parent_id))
        .collect();
    roots.sort_by_key(|c| c.created);
    for root in roots {
        out.push((0, root));
        visit(checkpoints, &root.id, 1, &mut out);
    }
    out
}

impl App {
    // -- Storage ------------------------------------------------------------

    pub(super) fn tab_storage(&mut self, ui: &mut Ui, vm: &VmSummary, busy: bool) {
        let p = self.palette;
        let Some(details) = self.vm_view.details.clone() else { return };
        let id = vm.id.clone();
        let off = vm.state == VmState::Off;
        let mut cmds = Vec::new();
        widgets::cap_width(ui, 1040.0);
        ui.spacing_mut().item_spacing.y = 10.0;

        widgets::section(ui, &p, icons::HARD_DRIVES, t!("Hard drives"), |ui| {
            if details.disks.is_empty() {
                ui.label(RichText::new(t!("No hard drive is attached.")).color(p.text_dim));
            }
            for disk in &details.disks {
                row_frame(&p).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icons::HARD_DRIVE).size(24.0).color(p.accent));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.horizontal(|ui| {
                                let title = match disk.disk_number {
                                    Some(n) => t!("Physical disk {n}", n = n),
                                    None => file_name(&disk.path).to_owned(),
                                };
                                ui.label(RichText::new(title).strong());
                                widgets::tag(ui, &p, &disk.slot.label(), p.text_dim);
                                if let Some(vhd) = &disk.vhd {
                                    widgets::tag(ui, &p, &format!("{} {}", vhd.kind, vhd.format), p.accent);
                                }
                            });
                            if disk.disk_number.is_none() {
                                ui.add(egui::Label::new(RichText::new(&disk.path).size(12.0).color(p.text_dim)).truncate().selectable(true));
                            }
                            match &disk.vhd {
                                Some(vhd) => {
                                    ui.horizontal(|ui| {
                                        let used = vhd.file_size as f32 / vhd.size.max(1) as f32;
                                        widgets::meter(ui, &p, used, 160.0, p.accent);
                                        ui.label(
                                            RichText::new(t!("{size} on the host of {size2} capacity", size = fmt_bytes(vhd.file_size), size2 = fmt_bytes(vhd.size)))
                                                .size(12.0)
                                                .color(p.text_dim),
                                        );
                                    });
                                    if !vhd.parent_path.is_empty() {
                                        ui.label(RichText::new(t!("Parent: {path}", path = vhd.parent_path)).size(12.0).color(p.text_dim));
                                    }
                                }
                                None if disk.disk_number.is_none() => {
                                    ui.label(RichText::new(t!("The disk file could not be read.")).size(12.0).color(p.warn));
                                }
                                None => {}
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(!busy, egui::Button::new(widgets::icon_text(icons::EJECT, t!("Detach"))))
                                .on_hover_text(t!("Detaches the disk from this virtual machine. The file is kept."))
                                .clicked()
                            {
                                cmds.push(Cmd::Dialog(Dialog::confirm(
                                    t!("Detach hard drive"),
                                    t!("Detach {path} from this virtual machine? The disk file is not deleted.", path = file_name(&disk.path)),
                                    t!("Detach"),
                                    false,
                                    Action::RemoveDisk { id: id.clone(), slot: disk.slot.clone() },
                                )));
                            }
                            if disk.disk_number.is_none() {
                                if ui.button(widgets::icon_text(icons::WRENCH, t!("Edit…"))).on_hover_text(t!("Inspect, expand, compact or convert this disk")).clicked() {
                                    cmds.push(Cmd::Dialog(Dialog::disks(&disk.path)));
                                }
                                if widgets::icon_button(ui, icons::FOLDER_OPEN, t!("Show in File Explorer")).clicked() {
                                    cmds.push(Cmd::Run(Action::OpenPath { path: disk.path.clone() }));
                                }
                            }
                        });
                    });
                });
            }
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, egui::Button::new(widgets::icon_text(icons::PLUS, t!("New disk…")))).clicked() {
                    let leaf = folders::leaf(&vm.name);
                    let name = format!("{leaf}-{}.vhdx", details.disks.len() + 1);
                    let dir = details
                        .disks
                        .first()
                        .filter(|d| d.disk_number.is_none())
                        .map(|d| parent_dir(&d.path))
                        .filter(|d| !d.is_empty())
                        .unwrap_or_else(|| join_path(&details.path, "Virtual Hard Disks"));
                    cmds.push(Cmd::Dialog(Dialog::new_disk(&join_path(&dir, &name), Some((id.clone(), leaf)))));
                }
                if ui.add_enabled(!busy, egui::Button::new(widgets::icon_text(icons::LINK, t!("Attach existing disk…")))).clicked() {
                    cmds.push(Cmd::Pick(PickTarget::AttachDisk(id.clone()), PickKind::File(t!("Virtual hard disks"), VHD_EXTENSIONS)));
                }
                ui.label(RichText::new(t!("{scsi_controllers} SCSI controller(s)", scsi_controllers = details.scsi_controllers)).size(12.0).color(p.text_dim));
                if details.scsi_controllers < 4
                    && ui
                        .add_enabled(off && !busy, egui::Button::new(t!("Add controller")).small())
                        .on_disabled_hover_text(t!("Turn the virtual machine off to add a controller."))
                        .clicked()
                {
                    cmds.push(Cmd::Run(Action::AddScsiController { id: id.clone() }));
                }
            });
        });

        widgets::section(ui, &p, icons::DISC, t!("DVD drives"), |ui| {
            if details.dvds.is_empty() {
                ui.label(RichText::new(t!("No DVD drive.")).color(p.text_dim));
            }
            for dvd in &details.dvds {
                row_frame(&p).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icons::DISC).size(24.0).color(p.accent));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.horizontal(|ui| {
                                if dvd.path.is_empty() {
                                    ui.label(RichText::new(t!("Empty")).color(p.text_dim));
                                } else {
                                    ui.label(RichText::new(file_name(&dvd.path)).strong());
                                }
                                widgets::tag(ui, &p, &dvd.slot.label(), p.text_dim);
                                if crate::media::is_setup_disc(&dvd.path) {
                                    widgets::tag(ui, &p, t!("Setup answers"), p.accent)
                                        .on_hover_text(t!("Answers the installer's questions. Remove it once the operating system is installed; the Overview offers that."));
                                }
                            });
                            if !dvd.path.is_empty() {
                                ui.add(egui::Label::new(RichText::new(&dvd.path).size(12.0).color(p.text_dim)).truncate().selectable(true));
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::icon_button(ui, icons::TRASH, t!("Remove this DVD drive")).clicked() {
                                cmds.push(Cmd::Run(Action::RemoveDvd { id: id.clone(), slot: dvd.slot.clone() }));
                            }
                            if ui.add_enabled(!dvd.path.is_empty() && !busy, egui::Button::new(widgets::icon_text(icons::EJECT, t!("Eject")))).clicked() {
                                cmds.push(Cmd::Run(Action::SetDvdMedia { id: id.clone(), slot: dvd.slot.clone(), path: String::new() }));
                            }
                            if ui.add_enabled(!busy, egui::Button::new(widgets::icon_text(icons::DISC, t!("Insert ISO…")))).clicked() {
                                cmds.push(Cmd::Pick(PickTarget::InsertIso(id.clone(), dvd.slot.clone()), PickKind::File(t!("Disc images"), ISO_EXTENSIONS)));
                            }
                        });
                    });
                });
            }
            if ui.add_enabled(!busy, egui::Button::new(widgets::icon_text(icons::PLUS, t!("Add DVD drive")))).clicked() {
                cmds.push(Cmd::Run(Action::AddDvd { id: id.clone(), path: String::new() }));
            }
        });
        self.cmds.extend(cmds);
    }

    // -- Network ------------------------------------------------------------

    pub(super) fn tab_network(&mut self, ui: &mut Ui, vm: &VmSummary, busy: bool) {
        let p = self.palette;
        let Some(details) = self.vm_view.details.clone() else { return };
        let id = vm.id.clone();
        // Only switches for everyone, and those of this folder or one above.
        let folder = folders::folder_of(&vm.name);
        let usable: Vec<VSwitch> = self.switches_for(&folder).into_iter().cloned().collect();
        let hidden = self.switches.len() - usable.len();
        let advanced = self.settings.advanced;
        let mut cmds = Vec::new();
        widgets::cap_width(ui, 820.0);
        ui.spacing_mut().item_spacing.y = 10.0;

        let switch_combo = |ui: &mut Ui, salt: &str, value: &mut String| {
            super::dialogs::network_combo(ui, salt, value, &usable);
        };

        if details.nics.is_empty() {
            widgets::card(ui, &p, |ui| {
                widgets::empty_state(ui, &p, icons::PLUGS, t!("No network adapter"), t!("Add one to connect this virtual machine to a virtual switch."));
            });
        }
        for nic in &details.nics {
            let title = if nic.legacy { t!("{name} (legacy)", name = nic.name) } else { nic.name.clone() };
            widgets::section(ui, &p, icons::NETWORK, &title, |ui| {
                let draft = self.vm_view.nics.entry(nic.id.clone()).or_default();
                ui.horizontal(|ui| {
                    if nic.switch_name.is_empty() {
                        widgets::badge(ui, &p, t!("Not connected"), p.off);
                    } else {
                        let known = self.switches.iter().find(|s| s.name == nic.switch_name);
                        let text = known.map(super::dialogs::switch_display_name).unwrap_or_else(|| nic.switch_name.clone());
                        let badge = widgets::badge(ui, &p, &text, p.running);
                        if let Some(switch) = known {
                            let (kind, description) = super::dialogs::switch_purpose(switch);
                            badge.on_hover_text(format!("{kind}. {description}"));
                        }
                    }
                    ui.label(RichText::new(format!("MAC {}", fmt_mac(&nic.mac_address))).size(12.5).color(p.text_dim));
                    if !nic.ip_addresses.is_empty() {
                        ui.add(
                            egui::Label::new(RichText::new(nic.ip_addresses.join("   ")).size(12.5).color(p.text_dim))
                                .truncate()
                                .selectable(true),
                        );
                    }
                });
                egui::Grid::new(("nic", &nic.id)).num_columns(2).spacing([24.0, 8.0]).show(ui, |ui| {
                    ui.label(t!("Virtual switch"));
                    switch_combo(ui, &format!("switch-{}", nic.id), &mut draft.value.switch_name);
                    ui.end_row();

                    // The rest is for special cases.
                    if !advanced {
                        return;
                    }

                    ui.label("VLAN");
                    ui.horizontal(|ui| {
                        let mut tagged = draft.value.vlan_id.is_some();
                        if ui.checkbox(&mut tagged, t!("Tag traffic with VLAN ID")).changed() {
                            draft.value.vlan_id = tagged.then_some(1);
                        }
                        if let Some(vlan) = &mut draft.value.vlan_id {
                            ui.add(egui::DragValue::new(vlan).range(1..=4094));
                        }
                    });
                    ui.end_row();

                    ui.label(t!("MAC address"));
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut draft.value.dynamic_mac, t!("Dynamic"));
                        if !draft.value.dynamic_mac {
                            ui.add(
                                egui::TextEdit::singleline(&mut draft.value.mac_address)
                                    .hint_text("00-15-5D-00-00-00")
                                    .desired_width(150.0)
                                    .font(egui::TextStyle::Monospace),
                            );
                        }
                    });
                    ui.end_row();

                    ui.label(t!("MAC spoofing"));
                    ui.checkbox(&mut draft.value.mac_spoofing, t!("Allow the guest to change its MAC address"))
                        .on_hover_text(t!("Needed for nested virtualization and some clustering software."));
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    let (apply, revert) = apply_bar(ui, &p, draft.dirty(), busy);
                    if apply {
                        cmds.push(Cmd::Run(Action::SetNic {
                            id: id.clone(),
                            nic_id: nic.id.clone(),
                            nic_name: nic.name.clone(),
                            config: draft.value.clone(),
                        }));
                    }
                    if revert {
                        draft.revert();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add_enabled(!busy, egui::Button::new(widgets::icon_text(icons::TRASH, t!("Remove")))).clicked() {
                            cmds.push(Cmd::Dialog(Dialog::confirm(
                                t!("Remove network adapter"),
                                t!("Remove {name} from this virtual machine?", name = nic.name),
                                t!("Remove"),
                                true,
                                Action::RemoveNic { id: id.clone(), nic_id: nic.id.clone(), nic_name: nic.name.clone() },
                            )));
                        }
                    });
                });
            });
        }

        ui.horizontal(|ui| {
            // Preselect the first switch for the next adapter.
            if self.vm_view.new_nic_switch.is_empty()
                && let Some(first) = usable.first()
            {
                self.vm_view.new_nic_switch = first.name.clone();
            }
            if ui.add_enabled(!busy, egui::Button::new(widgets::icon_text(icons::PLUS, t!("Add network adapter")))).clicked() {
                cmds.push(Cmd::Run(Action::AddNic { id: id.clone(), switch_name: self.vm_view.new_nic_switch.clone() }));
            }
            ui.label(RichText::new(t!("connected to")).color(p.text_dim));
            let mut value = std::mem::take(&mut self.vm_view.new_nic_switch);
            switch_combo(ui, "new-nic-switch", &mut value);
            self.vm_view.new_nic_switch = value;
            if ui.button(widgets::icon_text(icons::GEAR_SIX, t!("Manage switches…"))).clicked() {
                cmds.push(Cmd::Dialog(Dialog::switches()));
            }
        });
        if hidden > 0 {
            widgets::hint(ui, &p, &t!("{count} switch(es) belong to other folders and cannot be used by this virtual machine.", count = hidden));
        }
        self.cmds.extend(cmds);
    }

    // -- Checkpoints --------------------------------------------------------

    pub(super) fn tab_checkpoints(&mut self, ui: &mut Ui, vm: &VmSummary, busy: bool) {
        let p = self.palette;
        let Some(details) = self.vm_view.details.clone() else { return };
        let id = vm.id.clone();
        let mut cmds = Vec::new();
        widgets::cap_width(ui, 900.0);
        ui.spacing_mut().item_spacing.y = 10.0;

        let gpu_blocked = !details.gpu.adapters.is_empty() && vm.state.is_active();
        let disabled = details.general.checkpoint_type == "Disabled";
        widgets::card(ui, &p, |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.vm_view.checkpoint_name)
                        .hint_text(t!("Checkpoint name (optional)"))
                        .desired_width(300.0),
                );
                let enabled = vm.state.can_checkpoint() && !busy && !disabled && !gpu_blocked;
                if ui.add_enabled(enabled, widgets::primary(&p, widgets::icon_text(icons::CAMERA, t!("Take checkpoint")))).clicked() {
                    cmds.push(Cmd::Run(Action::Checkpoint {
                        id: id.clone(),
                        name: vm.name.clone(),
                        checkpoint_name: std::mem::take(&mut self.vm_view.checkpoint_name),
                    }));
                }
                ui.label(RichText::new(t!("Type: {kind}", kind = details.general.checkpoint_type)).size(12.0).color(p.text_dim));
            });
            if disabled {
                widgets::hint(ui, &p, t!("Checkpoints are disabled for this virtual machine (Settings › Automatic actions and checkpoints)."));
            } else if gpu_blocked {
                widgets::hint(ui, &p, t!("Checkpoints cannot be taken while a GPU partition is in use. Turn the virtual machine off first."));
            }
        });

        widgets::section(ui, &p, icons::TREE_STRUCTURE, t!("Checkpoint tree"), |ui| {
            if details.checkpoints.is_empty() {
                widgets::empty_state(ui, &p, icons::CAMERA_SLASH, t!("No checkpoints"), t!("A checkpoint captures the virtual machine so you can return to this point later."));
                return;
            }
            let rows = checkpoint_rows(&details.checkpoints);
            let now_row = |ui: &mut Ui, depth: usize| {
                ui.horizontal(|ui| {
                    ui.add_space(depth as f32 * 22.0 + 4.0);
                    ui.label(RichText::new(icons::PLAY_CIRCLE).color(p.running));
                    ui.label(RichText::new(t!("Now")).strong().color(p.running));
                    ui.label(RichText::new(t!("the virtual machine's current state")).size(12.0).color(p.text_dim));
                });
            };
            for (depth, checkpoint) in &rows {
                row_frame(&p).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add_space(*depth as f32 * 22.0);
                        ui.label(RichText::new(icons::CAMERA).color(p.accent));
                        ui.label(RichText::new(&checkpoint.name).strong());
                        widgets::tag(ui, &p, &checkpoint.kind, p.text_dim);
                        ui.label(RichText::new(fmt_relative(checkpoint.created)).size(12.0).color(p.text_dim))
                            .on_hover_text(fmt_time(checkpoint.created));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_enabled_ui(!busy, |ui| {
                                ui.menu_button(icons::DOTS_THREE, |ui| {
                                    ui.set_min_width(200.0);
                                    if ui.button(widgets::icon_text(icons::PENCIL_SIMPLE, t!("Rename…"))).clicked() {
                                        cmds.push(Cmd::Dialog(Dialog::rename_checkpoint(&id, checkpoint)));
                                        ui.close();
                                    }
                                    if ui.button(widgets::icon_text(icons::EXPORT, t!("Export…"))).clicked() {
                                        cmds.push(Cmd::Dialog(Dialog::export_checkpoint(&id, checkpoint)));
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.button(RichText::new(widgets::icon_text(icons::TRASH, t!("Delete checkpoint…"))).color(p.danger)).clicked() {
                                        cmds.push(Cmd::Dialog(Dialog::confirm(
                                            t!("Delete checkpoint"),
                                            t!("Delete the checkpoint \"{name}\"? Its changes are merged into the virtual machine; later checkpoints are kept.", name = checkpoint.name),
                                            t!("Delete"),
                                            true,
                                            Action::DeleteCheckpoint { id: id.clone(), checkpoint_id: checkpoint.id.clone(), checkpoint_name: checkpoint.name.clone(), include_children: false },
                                        )));
                                        ui.close();
                                    }
                                    if ui.button(RichText::new(widgets::icon_text(icons::TREE_STRUCTURE, t!("Delete subtree…"))).color(p.danger)).clicked() {
                                        cmds.push(Cmd::Dialog(Dialog::confirm(
                                            t!("Delete checkpoint subtree"),
                                            t!("Delete \"{name}\" and every checkpoint taken after it?", name = checkpoint.name),
                                            t!("Delete subtree"),
                                            true,
                                            Action::DeleteCheckpoint { id: id.clone(), checkpoint_id: checkpoint.id.clone(), checkpoint_name: checkpoint.name.clone(), include_children: true },
                                        )));
                                        ui.close();
                                    }
                                });
                                if ui.button(widgets::icon_text(icons::CLOCK_COUNTER_CLOCKWISE, t!("Apply"))).on_hover_text(t!("Return the virtual machine to this checkpoint")).clicked() {
                                    cmds.push(Cmd::Dialog(Dialog::confirm(
                                        t!("Apply checkpoint"),
                                        t!("Return {name} to the checkpoint \"{name2}\"? Its current state is lost unless you take a checkpoint first.", name = folders::leaf(&vm.name), name2 = checkpoint.name),
                                        t!("Apply"),
                                        true,
                                        Action::ApplyCheckpoint { id: id.clone(), checkpoint_id: checkpoint.id.clone(), checkpoint_name: checkpoint.name.clone() },
                                    )));
                                }
                            });
                        });
                    });
                });
                // "Now" hangs directly below the checkpoint the virtual
                // machine currently descends from.
                if checkpoint.id == details.current_checkpoint_id {
                    now_row(ui, depth + 1);
                }
            }
            if details.current_checkpoint_id.is_empty() {
                now_row(ui, 0);
            }
        });
        self.cmds.extend(cmds);
    }

    // -- Files --------------------------------------------------------------

    pub(super) fn tab_files(&mut self, ui: &mut Ui, vm: &VmSummary, busy: bool) {
        let p = self.palette;
        let id = vm.id.clone();
        let running = vm.state == VmState::Running;
        let mut cmds = Vec::new();
        widgets::cap_width(ui, 1040.0);
        ui.spacing_mut().item_spacing.y = 10.0;

        // 1. Quick send (Guest Service Interface).
        widgets::section(ui, &p, icons::PAPER_PLANE_TILT, t!("Send files to the guest"), |ui| {
            // Windows does not let File Explorer drop onto an elevated window.
            let elevated = self.host.as_ref().is_some_and(|h| h.is_admin);
            let tip = if elevated { "" } else { t!(" Tip: drop files anywhere on this window.") };
            widgets::hint(
                ui,
                &p,
                &t!("Copies files or whole folders into the running guest. No password needed, and it works with Linux guests too. The Guest Service Interface is switched on automatically.{tip}", tip = tip),
            );
            let files = &mut self.vm_view.files;
            if !files.send_queue.is_empty() {
                let mut remove = None;
                for (index, path) in files.send_queue.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icons::FILE).color(p.text_dim));
                        ui.add(egui::Label::new(path).truncate());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::icon_button(ui, icons::X, t!("Remove from the list")).clicked() {
                                remove = Some(index);
                            }
                        });
                    });
                }
                if let Some(index) = remove {
                    files.send_queue.remove(index);
                }
            }
            ui.horizontal(|ui| {
                if ui.button(widgets::icon_text(icons::FILE_PLUS, t!("Add files…"))).clicked() {
                    cmds.push(Cmd::Pick(PickTarget::SendFiles, PickKind::Files));
                }
                if ui.button(widgets::icon_text(icons::FOLDER_PLUS, t!("Add folder…"))).clicked() {
                    cmds.push(Cmd::Pick(PickTarget::SendFiles, PickKind::Folder));
                }
            });
            ui.horizontal(|ui| {
                ui.label(t!("Destination in the guest"));
                let changed = ui
                    .add(egui::TextEdit::singleline(&mut self.settings.guest_destination).hint_text("C:\\Temp  or  /tmp").desired_width(300.0))
                    .lost_focus();
                if changed {
                    cmds.push(Cmd::SaveSettings);
                }
                let files = &mut self.vm_view.files;
                let ready = running && !busy && !files.send_queue.is_empty() && !self.settings.guest_destination.trim().is_empty();
                let label = widgets::icon_text(icons::PAPER_PLANE_TILT, &t!("Send {count}", count = files.send_queue.len()));
                if ui
                    .add_enabled(ready, widgets::primary(&p, label))
                    .on_disabled_hover_text(if running { t!("Add files to send first.") } else { t!("The virtual machine must be running.") })
                    .clicked()
                {
                    cmds.push(Cmd::Run(Action::SendToGuest {
                        id: id.clone(),
                        name: vm.name.clone(),
                        sources: std::mem::take(&mut files.send_queue),
                        destination: self.settings.guest_destination.trim().to_owned(),
                    }));
                }
            });
        });

        // 2. Guest browser (PowerShell Direct).
        widgets::section(ui, &p, icons::FOLDERS, t!("Browse the guest"), |ui| {
            let files = &mut self.vm_view.files;
            if !files.connected {
                widgets::hint(ui, &p, t!("Sign in to a running Windows guest to browse it and copy files in both directions (PowerShell Direct). Credentials are kept in memory only."));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut files.cred.user).hint_text(t!("User name")).desired_width(170.0));
                    let password = ui.add(egui::TextEdit::singleline(&mut files.cred.password).hint_text(t!("Password")).password(true).desired_width(170.0));
                    let submit = password.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let ready = running && !files.loading && !files.cred.user.trim().is_empty();
                    let clicked = ui
                        .add_enabled(ready, egui::Button::new(widgets::icon_text(icons::SIGN_IN, t!("Connect"))))
                        .on_disabled_hover_text(if running { t!("Enter a user name.") } else { t!("The virtual machine must be running.") })
                        .clicked();
                    if (clicked || submit) && ready {
                        cmds.push(Cmd::GuestNavigate(String::new()));
                    }
                    if files.loading {
                        ui.spinner();
                    }
                });
                if let Some(error) = &files.error {
                    widgets::notice(ui, &p, icons::WARNING_CIRCLE, p.danger, error);
                }
                return;
            }

            let current = files.listing.as_ref().map(|l| l.path.clone()).unwrap_or_default();
            ui.horizontal(|ui| {
                if ui.add_enabled(!current.is_empty(), egui::Button::new(icons::ARROW_UP)).on_hover_text(t!("Up one level")).clicked() {
                    cmds.push(Cmd::GuestNavigate(parent_dir(&current)));
                }
                if ui.button(icons::ARROWS_CLOCKWISE).on_hover_text(t!("Refresh")).clicked() {
                    cmds.push(Cmd::GuestNavigate(current.clone()));
                }
                let edit = ui.add(egui::TextEdit::singleline(&mut files.path_input).hint_text(t!("Path in the guest")).desired_width((ui.available_width() - 260.0).max(120.0)));
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    cmds.push(Cmd::GuestNavigate(files.path_input.trim().to_owned()));
                }
                if files.loading {
                    ui.spinner();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(widgets::icon_text(icons::SIGN_OUT, t!("Disconnect"))).clicked() {
                        files.connected = false;
                        files.listing = None;
                        files.cred.password.clear();
                        files.selected.clear();
                    }
                    ui.label(RichText::new(&files.cred.user).size(12.0).color(p.text_dim));
                });
            });
            if let Some(error) = &files.error {
                widgets::notice(ui, &p, icons::WARNING_CIRCLE, p.danger, error);
            }

            let entries = files.listing.as_ref().map(|l| l.entries.clone()).unwrap_or_default();
            let mut sorted = entries;
            sorted.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
            let at_drives = current.is_empty();

            egui::ScrollArea::vertical().id_salt("guest-files").max_height(340.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                if sorted.is_empty() && !files.loading {
                    ui.label(RichText::new(t!("This folder is empty.")).color(p.text_dim));
                }
                for entry in &sorted {
                    let full = if at_drives { entry.name.clone() } else { join_path(&current, &entry.name) };
                    ui.horizontal(|ui| {
                        if !at_drives {
                            let mut checked = files.selected.contains(&full);
                            if ui.checkbox(&mut checked, "").changed() {
                                if checked {
                                    files.selected.insert(full.clone());
                                } else {
                                    files.selected.remove(&full);
                                }
                            }
                        }
                        let icon = if at_drives { icons::HARD_DRIVE } else if entry.is_dir { icons::FOLDER } else { icons::FILE };
                        ui.label(RichText::new(icon).color(if entry.is_dir { p.paused } else { p.text_dim }));
                        if entry.is_dir {
                            if ui.add(egui::Button::new(&entry.name).frame(false)).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                cmds.push(Cmd::GuestNavigate(full.clone()));
                            }
                        } else {
                            ui.add(egui::Label::new(&entry.name).truncate());
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(6.0);
                            ui.label(RichText::new(fmt_time(entry.modified)).size(12.0).color(p.text_dim));
                            if !entry.is_dir {
                                ui.label(RichText::new(fmt_bytes(entry.size)).size(12.0).color(p.text_dim));
                            }
                        });
                    });
                }
            });

            if !at_drives {
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.add_enabled(!busy, egui::Button::new(widgets::icon_text(icons::UPLOAD_SIMPLE, t!("Upload files…")))).clicked() {
                        cmds.push(Cmd::Pick(PickTarget::GuestUpload, PickKind::Files));
                    }
                    if ui.add_enabled(!busy, egui::Button::new(widgets::icon_text(icons::FOLDER_SIMPLE_PLUS, t!("Upload folder…")))).clicked() {
                        cmds.push(Cmd::Pick(PickTarget::GuestUpload, PickKind::Folder));
                    }
                    let count = files.selected.len();
                    if ui.add_enabled(count > 0 && !busy, egui::Button::new(widgets::icon_text(icons::DOWNLOAD_SIMPLE, &t!("Download ({count})…", count = count)))).clicked() {
                        cmds.push(Cmd::Pick(PickTarget::GuestDownload(super::selected_set(&files.selected)), PickKind::Folder));
                    }
                    if ui
                        .add_enabled(count > 0 && !busy, egui::Button::new(RichText::new(widgets::icon_text(icons::TRASH, &t!("Delete ({count})…", count = count))).color(p.danger)))
                        .clicked()
                    {
                        cmds.push(Cmd::Dialog(Dialog::confirm(
                            t!("Delete in guest"),
                            t!("Permanently delete {count} selected item(s) inside the guest?", count = count),
                            t!("Delete"),
                            true,
                            Action::GuestDelete { id: id.clone(), cred: files.cred.clone(), paths: super::selected_set(&files.selected) },
                        )));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let name = files.new_folder.trim().to_owned();
                        if ui.add_enabled(!name.is_empty() && !busy, egui::Button::new(t!("Create"))).clicked() {
                            cmds.push(Cmd::Run(Action::GuestMkdir { id: id.clone(), cred: files.cred.clone(), path: join_path(&current, &name) }));
                            files.new_folder.clear();
                        }
                        ui.add(egui::TextEdit::singleline(&mut files.new_folder).hint_text(t!("New folder name")).desired_width(150.0));
                    });
                });
            }
        });

        // 3. Offline access to the virtual disks.
        let details = self.vm_view.details.clone();
        widgets::section(ui, &p, icons::HARD_DRIVES, t!("Open virtual disks on this computer"), |ui| {
            widgets::hint(ui, &p, t!("While the virtual machine is off, its disks can be mounted here and browsed in File Explorer. Dismount before starting it again."));
            let Some(details) = details else {
                ui.spinner();
                return;
            };
            let disks: Vec<&DiskDrive> = details.disks.iter().filter(|d| d.disk_number.is_none() && !d.path.is_empty()).collect();
            if disks.is_empty() {
                ui.label(RichText::new(t!("No virtual hard disk is attached.")).color(p.text_dim));
            }
            let off = vm.state == VmState::Off;
            for disk in disks {
                let mounted = self.mounts.get(&disk.path.to_lowercase());
                row_frame(&p).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icons::HARD_DRIVE).size(20.0).color(p.accent));
                        ui.label(RichText::new(file_name(&disk.path)).strong());
                        match mounted {
                            Some(volumes) => {
                                widgets::badge(ui, &p, t!("Mounted"), p.running);
                                for volume in volumes {
                                    let label = if volume.label.is_empty() { volume.root.clone() } else { format!("{}  {}", volume.root, volume.label) };
                                    if ui.button(widgets::icon_text(icons::FOLDER_OPEN, &label)).on_hover_text(format!("{} · {}", volume.file_system, fmt_bytes(volume.size))).clicked() {
                                        cmds.push(Cmd::Run(Action::OpenPath { path: volume.root.clone() }));
                                    }
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.button(widgets::icon_text(icons::EJECT, t!("Dismount"))).clicked() {
                                        cmds.push(Cmd::Run(Action::DismountVhd { path: disk.path.clone() }));
                                    }
                                });
                            }
                            None => {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let tip = t!("Turn the virtual machine off to mount its disks.");
                                    if ui.add_enabled(off, egui::Button::new(t!("Mount read-write"))).on_disabled_hover_text(tip).clicked() {
                                        cmds.push(Cmd::Run(Action::MountVhd { path: disk.path.clone(), read_only: false }));
                                    }
                                    if ui.add_enabled(off, egui::Button::new(t!("Mount read-only"))).on_disabled_hover_text(tip).clicked() {
                                        cmds.push(Cmd::Run(Action::MountVhd { path: disk.path.clone(), read_only: true }));
                                    }
                                });
                            }
                        }
                    });
                });
            }
        });
        self.cmds.extend(cmds);
    }

    // -- Advanced -----------------------------------------------------------

    pub(super) fn tab_advanced(&mut self, ui: &mut Ui, vm: &VmSummary, busy: bool) {
        let p = self.palette;
        let Some(details) = self.vm_view.details.clone() else { return };
        let id = vm.id.clone();
        let off = vm.state == VmState::Off;
        let mut cmds = Vec::new();
        widgets::cap_width(ui, 820.0);
        ui.spacing_mut().item_spacing.y = 10.0;

        widgets::section(ui, &p, icons::GRAPHICS_CARD, t!("GPU acceleration"), |ui| {
            let adapter = details.gpu.adapters.first();
            let gpus = self.host_gpus.clone();
            match adapter {
                None => {
                    ui.horizontal(|ui| {
                        widgets::badge(ui, &p, t!("Not enabled"), p.off);
                        ui.label(t!("This virtual machine renders with the basic software display adapter."));
                    });
                    widgets::hint(
                        ui,
                        &p,
                        t!("GPU acceleration shares a slice of this computer's graphics card with the guest (GPU partitioning). Setup attaches the GPU, prepares the virtual machine's memory-mapped I/O space and installs the matching driver inside a Windows guest."),
                    );
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(off && !busy, widgets::primary(&p, widgets::icon_text(icons::LIGHTNING, t!("Set up GPU acceleration…"))))
                            .on_disabled_hover_text(t!("Turn the virtual machine off first."))
                            .clicked()
                        {
                            cmds.push(Cmd::Dialog(Dialog::gpu(vm, None)));
                        }
                        if !off {
                            ui.label(RichText::new(t!("Turn the virtual machine off first.")).size(12.0).color(p.text_dim));
                        }
                    });
                }
                Some(adapter) => {
                    let host_gpu = gpus
                        .as_ref()
                        .and_then(|r| r.as_ref().ok())
                        .and_then(|list| list.iter().find(|g| !g.instance_path.is_empty() && g.instance_path.eq_ignore_ascii_case(&adapter.instance_path)).or_else(|| list.iter().find(|g| g.partitionable && adapter.instance_path.is_empty())))
                        .cloned();
                    ui.horizontal(|ui| {
                        widgets::badge(ui, &p, "On", p.running);
                        match &host_gpu {
                            Some(gpu) => {
                                ui.label(RichText::new(&gpu.name).strong());
                                ui.label(RichText::new(t!("driver {version}", version = gpu.driver_version)).size(12.0).color(p.text_dim));
                            }
                            None => {
                                ui.label(RichText::new(t!("A GPU partition is attached.")).strong());
                            }
                        }
                    });
                    egui::Grid::new("gpu").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
                        widgets::kv(ui, &p, t!("Memory-mapped I/O"), t!("{size} low, {size2} high", size = fmt_bytes(details.gpu.low_mmio), size2 = fmt_bytes(details.gpu.high_mmio)));
                        widgets::kv(ui, &p, t!("Guest cache control"), if details.gpu.guest_controlled_cache_types { t!("Enabled") } else { t!("Disabled") });
                    });
                    widgets::hint(
                        ui,
                        &p,
                        t!("After updating the graphics driver on this computer, update the guest's copy too: the two versions must match. While a GPU partition is in use, the virtual machine cannot be saved or checkpointed."),
                    );
                    ui.horizontal(|ui| {
                        let tip = t!("Turn the virtual machine off first.");
                        let pnp = host_gpu.as_ref().map(|g| g.pnp_device_id.clone()).unwrap_or_default();
                        if ui
                            .add_enabled(off && !busy && !pnp.is_empty(), egui::Button::new(widgets::icon_text(icons::ARROWS_CLOCKWISE, t!("Update guest drivers"))))
                            .on_disabled_hover_text(tip)
                            .clicked()
                        {
                            cmds.push(Cmd::Run(Action::UpdateGpuDrivers { id: id.clone(), name: vm.name.clone(), pnp_device_id: pnp }));
                        }
                        if ui.add_enabled(off && !busy, egui::Button::new(widgets::icon_text(icons::SLIDERS_HORIZONTAL, t!("Reconfigure…")))).on_disabled_hover_text(tip).clicked() {
                            cmds.push(Cmd::Dialog(Dialog::gpu(vm, Some(adapter))));
                        }
                        if ui.add_enabled(off && !busy, egui::Button::new(RichText::new(widgets::icon_text(icons::PROHIBIT, t!("Disable"))).color(p.danger))).on_disabled_hover_text(tip).clicked() {
                            cmds.push(Cmd::Dialog(Dialog::confirm(
                                t!("Disable GPU acceleration"),
                                t!("Detach the GPU partition from this virtual machine? Driver files already copied into the guest are left in place.").into(),
                                t!("Disable"),
                                true,
                                Action::DisableGpu { id: id.clone(), name: vm.name.clone() },
                            )));
                        }
                    });
                }
            }
            if let Some(Err(error)) = &gpus {
                widgets::notice(ui, &p, icons::WARNING_CIRCLE, p.danger, &t!("Could not list this computer's GPUs: {error}", error = error));
            }
        });

        widgets::section(ui, &p, icons::INFO, t!("Configuration files"), |ui| {
            let mut open = None;
            egui::Grid::new("paths").num_columns(3).spacing([24.0, 6.0]).show(ui, |ui| {
                for (label, path) in [
                    (t!("Configuration"), &details.config_location),
                    (t!("Checkpoints"), &details.snapshot_location),
                    (t!("Smart paging"), &details.smart_paging_path),
                ] {
                    ui.label(RichText::new(label).color(p.text_dim));
                    ui.add(egui::Label::new(path).wrap().selectable(true));
                    if widgets::icon_button(ui, icons::FOLDER_OPEN, t!("Open in File Explorer")).clicked() {
                        open = Some(path.clone());
                    }
                    ui.end_row();
                }
                ui.label(RichText::new(t!("Virtual machine ID")).color(p.text_dim));
                ui.add(egui::Label::new(RichText::new(&details.id).monospace()).selectable(true));
                ui.end_row();
            });
            if let Some(path) = open {
                cmds.push(Cmd::Run(Action::OpenPath { path }));
            }
        });
        self.cmds.extend(cmds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cp(id: &str, parent: &str, created: i64) -> Checkpoint {
        Checkpoint {
            id: id.into(),
            name: id.into(),
            parent_id: parent.into(),
            created,
            kind: "Standard".into(),
        }
    }

    #[test]
    fn checkpoint_rows_form_a_depth_first_tree() {
        let all = vec![cp("b", "a", 20), cp("a", "", 10), cp("c", "a", 15), cp("d", "c", 30), cp("e", "", 5)];
        let rows: Vec<(usize, &str)> = checkpoint_rows(&all).into_iter().map(|(d, c)| (d, c.id.as_str())).collect();
        assert_eq!(rows, vec![(0, "e"), (0, "a"), (1, "c"), (2, "d"), (1, "b")]);
    }

    #[test]
    fn orphaned_checkpoints_become_roots() {
        let all = vec![cp("x", "missing-parent", 1), cp("y", "x", 2)];
        let rows: Vec<(usize, &str)> = checkpoint_rows(&all).into_iter().map(|(d, c)| (d, c.id.as_str())).collect();
        assert_eq!(rows, vec![(0, "x"), (1, "y")]);
    }

    #[test]
    fn cyclic_checkpoints_do_not_loop_forever() {
        let all = vec![cp("a", "b", 1), cp("b", "a", 2)];
        assert!(checkpoint_rows(&all).len() <= 2);
    }
}
