//! Left panel: search box and the folder / virtual machine tree.

use super::dialogs::Dialog;
use super::theme::Palette;
use super::{App, Cmd, Selection, widgets};
use crate::backend::Action;
use crate::folders::{self, Folder};
use crate::model::{VmState, VmSummary};
use eframe::egui::{self, Align2, FontId, Frame, Margin, Rect, Response, RichText, Sense, Ui};
use egui_phosphor::regular as icons;
use std::collections::HashSet;

const ROW_HEIGHT: f32 = 28.0;
const INDENT: f32 = 16.0;

/// Drag-and-drop payload: a VM being moved to another folder.
#[derive(Clone)]
struct DraggedVm {
    id: String,
    name: String,
}

/// Read-only data the tree needs while it is being drawn.
struct TreeContext<'a> {
    palette: Palette,
    vms: &'a [VmSummary],
    selection: &'a Selection,
    collapsed: &'a HashSet<&'a str>,
    busy: &'a HashSet<&'a str>,
}

enum Leading<'a> {
    /// Folder caret (expanded or not) followed by a folder icon.
    Folder { open: bool },
    /// State dot for a VM.
    Vm { state: VmState, busy: bool },
    /// A fixed icon (the "all virtual machines" row).
    Icon(&'a str),
}

struct RowResponse {
    response: Response,
    /// The click landed on the expand/collapse caret.
    on_caret: bool,
}

/// Paints one full-width tree row and returns its interaction.
fn row(
    ui: &mut Ui,
    p: &Palette,
    depth: usize,
    selected: bool,
    leading: Leading<'_>,
    label: &str,
    trailing: &str,
    drop_target: bool,
) -> RowResponse {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_HEIGHT), Sense::click_and_drag());
    let mut on_caret = false;
    if !ui.is_rect_visible(rect) {
        return RowResponse { response, on_caret };
    }
    widgets::row_background(ui, p, rect, selected, response.hovered());
    if drop_target {
        widgets::drop_outline(ui, p, rect);
    }
    let painter = ui.painter_at(rect);
    let mid = rect.center().y;
    let mut x = rect.left() + 6.0 + depth as f32 * INDENT;
    let icon_font = FontId::proportional(15.0);

    match leading {
        Leading::Folder { open } => {
            let caret_rect = Rect::from_min_max(egui::pos2(x - 4.0, rect.top()), egui::pos2(x + 14.0, rect.bottom()));
            if let Some(pos) = response.interact_pointer_pos() {
                on_caret = caret_rect.contains(pos);
            }
            let caret = if open { icons::CARET_DOWN } else { icons::CARET_RIGHT };
            painter.text(egui::pos2(x + 5.0, mid), Align2::CENTER_CENTER, caret, FontId::proportional(11.0), p.text_dim);
            x += 16.0;
            let icon = if open { icons::FOLDER_OPEN } else { icons::FOLDER };
            painter.text(egui::pos2(x + 8.0, mid), Align2::CENTER_CENTER, icon, icon_font, p.paused);
            x += 22.0;
        }
        Leading::Vm { state, busy } => {
            x += 16.0;
            let color = if busy { p.busy } else { p.state(state) };
            let center = egui::pos2(x + 8.0, mid);
            if state.is_active() || busy {
                painter.circle_filled(center, 4.5, color);
            } else {
                painter.circle_stroke(center, 4.0, egui::Stroke::new(1.5, color));
            }
            x += 22.0;
        }
        Leading::Icon(icon) => {
            painter.text(egui::pos2(x + 8.0, mid), Align2::CENTER_CENTER, icon, icon_font, p.accent);
            x += 24.0;
        }
    }

    let mut right = rect.right() - 8.0;
    if !trailing.is_empty() {
        let galley = painter.layout_no_wrap(trailing.to_owned(), FontId::proportional(11.5), p.text_dim);
        right -= galley.size().x;
        painter.galley(egui::pos2(right, mid - galley.size().y / 2.0), galley, p.text_dim);
        right -= 6.0;
    }
    let color = if selected { p.text } else { p.text.gamma_multiply(0.92) };
    let text_rect = Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(right.max(x), rect.bottom()));
    painter
        .with_clip_rect(text_rect)
        .text(egui::pos2(x, mid), Align2::LEFT_CENTER, label, FontId::proportional(13.5), color);
    RowResponse { response, on_caret }
}

/// Context menu of a folder (also used by the folder view's "more" button).
pub(super) fn folder_menu(ui: &mut Ui, vms: &[VmSummary], path: &str, cmds: &mut Vec<Cmd>) {
    ui.set_min_width(210.0);
    let inside = super::vms_in_folder(vms, path);
    let startable: Vec<&&VmSummary> = inside.iter().filter(|v| v.state.can_start()).collect();
    let running: Vec<&&VmSummary> = inside.iter().filter(|v| v.state.can_shut_down()).collect();

    if ui.button(widgets::icon_text(icons::PLUS, t!("New virtual machine here…"))).clicked() {
        cmds.push(Cmd::NewVm(path.to_owned()));
        ui.close();
    }
    if ui.button(widgets::icon_text(icons::FOLDER_PLUS, t!("New folder…"))).clicked() {
        cmds.push(Cmd::Dialog(Dialog::new_folder(path)));
        ui.close();
    }
    if !path.is_empty()
        && ui
            .button(widgets::icon_text(icons::SHARE_NETWORK, t!("New switch for this folder…")))
            .on_hover_text(t!("A network that only the virtual machines in this folder can use"))
            .clicked()
    {
        cmds.push(Cmd::Dialog(Dialog::switches_for_folder(path)));
        ui.close();
    }
    ui.separator();
    if ui
        .add_enabled(!startable.is_empty(), egui::Button::new(widgets::icon_text(icons::PLAY, &t!("Start all ({count})", count = startable.len()))))
        .clicked()
    {
        for vm in startable {
            cmds.push(Cmd::Run(Action::Start { id: vm.id.clone(), name: vm.name.clone() }));
        }
        ui.close();
    }
    if ui
        .add_enabled(!running.is_empty(), egui::Button::new(widgets::icon_text(icons::POWER, &t!("Shut down all ({count})", count = running.len()))))
        .clicked()
    {
        for vm in running {
            cmds.push(Cmd::Run(Action::ShutDown { id: vm.id.clone(), name: vm.name.clone() }));
        }
        ui.close();
    }
    if !path.is_empty() {
        ui.separator();
        if ui.button(widgets::icon_text(icons::PENCIL_SIMPLE, t!("Rename or move folder…"))).clicked() {
            cmds.push(Cmd::Dialog(Dialog::rename_folder(path)));
            ui.close();
        }
        let label = if inside.is_empty() { t!("Remove folder") } else { t!("Ungroup (move contents up)") };
        if ui.button(widgets::icon_text(icons::FOLDER_MINUS, label)).clicked() {
            cmds.push(Cmd::Dialog(Dialog::remove_folder(path, inside.len())));
            ui.close();
        }
    }
}

/// Handles a VM dropped on a folder row. Returns `true` while a compatible
/// drag hovers the row.
fn accept_drop(response: &Response, folder: &str, cmds: &mut Vec<Cmd>) -> bool {
    let hovering = response
        .dnd_hover_payload::<DraggedVm>()
        .is_some_and(|vm| folders::folder_of(&vm.name) != folder);
    if let Some(vm) = response.dnd_release_payload::<DraggedVm>()
        && folders::folder_of(&vm.name) != folder
    {
        cmds.push(Cmd::Run(Action::RenameVm {
            id: vm.id.clone(),
            name: vm.name.clone(),
            new_name: folders::join(folder, &folders::leaf(&vm.name)),
        }));
    }
    hovering
}

fn vm_row(ui: &mut Ui, tree: &TreeContext<'_>, vm: &VmSummary, depth: usize, label: &str, cmds: &mut Vec<Cmd>) {
    let p = &tree.palette;
    let busy = tree.busy.contains(vm.id.as_str());
    let selected = *tree.selection == Selection::Vm(vm.id.clone());
    let trailing = if vm.state == VmState::Running {
        format!("{}%", vm.cpu_usage)
    } else if vm.state.is_transitional() || vm.state == VmState::Paused || vm.state == VmState::Saved {
        vm.state.label().to_owned()
    } else {
        String::new()
    };
    let out = row(ui, p, depth, selected, Leading::Vm { state: vm.state, busy }, label, &trailing, false);
    let response = out.response.on_hover_text(format!("{}\n{}", vm.name, vm.state.label()));
    response.dnd_set_drag_payload(DraggedVm { id: vm.id.clone(), name: vm.name.clone() });
    if response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
    if response.clicked() {
        cmds.push(Cmd::Select(Selection::Vm(vm.id.clone())));
    }
    if response.double_clicked() {
        cmds.push(Cmd::Console(vm.id.clone()));
    }
    response.context_menu(|ui| App::vm_menu(ui, p, vm, busy, cmds));
}

fn folder_node(ui: &mut Ui, tree: &TreeContext<'_>, folder: &Folder, depth: usize, cmds: &mut Vec<Cmd>) {
    let p = &tree.palette;
    for child in folder.children.values() {
        let open = !tree.collapsed.contains(child.path.as_str());
        let selected = *tree.selection == Selection::Folder(child.path.clone());
        let total = child.total_vms();
        let out = row(
            ui,
            p,
            depth,
            selected,
            Leading::Folder { open },
            folders::folder_leaf(&child.path),
            &total.to_string(),
            false,
        );
        if accept_drop(&out.response, &child.path, cmds) {
            widgets::drop_outline(ui, p, out.response.rect);
        }
        if out.response.clicked() {
            if out.on_caret {
                cmds.push(Cmd::ToggleFolder(child.path.clone()));
            } else {
                cmds.push(Cmd::Select(Selection::Folder(child.path.clone())));
            }
        }
        if out.response.double_clicked() && !out.on_caret {
            cmds.push(Cmd::ToggleFolder(child.path.clone()));
        }
        out.response.context_menu(|ui| folder_menu(ui, tree.vms, &child.path, cmds));
        if open {
            folder_node(ui, tree, child, depth + 1, cmds);
        }
    }
    for &index in &folder.vms {
        let vm = &tree.vms[index];
        vm_row(ui, tree, vm, depth, &folders::leaf(&vm.name), cmds);
    }
}

impl App {
    pub(super) fn sidebar(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let frame = Frame::new().fill(p.panel).inner_margin(Margin { left: 8, right: 8, top: 4, bottom: 8 });
        egui::Panel::left("sidebar")
            .frame(frame)
            .resizable(true)
            .default_size(270.0)
            .size_range(210.0..=440.0)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text(t!("{icon}  Search virtual machines", icon = icons::MAGNIFYING_GLASS))
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(4.0);

                let folder_tree = self.folder_tree();
                let collapsed: HashSet<&str> = self.settings.collapsed_folders.iter().map(String::as_str).collect();
                let busy_ids: Vec<String> = self.vms.iter().filter(|v| self.vm_busy(&v.id)).map(|v| v.id.clone()).collect();
                let busy: HashSet<&str> = busy_ids.iter().map(String::as_str).collect();
                let tree = TreeContext {
                    palette: p,
                    vms: &self.vms,
                    selection: &self.selection,
                    collapsed: &collapsed,
                    busy: &busy,
                };
                let mut cmds = Vec::new();
                let query = self.search.trim().to_lowercase();

                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    if !query.is_empty() {
                        let matches: Vec<&VmSummary> =
                            self.vms.iter().filter(|v| v.name.to_lowercase().contains(&query)).collect();
                        if matches.is_empty() {
                            ui.add_space(12.0);
                            ui.vertical_centered(|ui| {
                                ui.label(RichText::new(t!("No virtual machine matches.")).color(p.text_dim));
                            });
                        }
                        for vm in matches {
                            // Search results are flat, so show the full path.
                            vm_row(ui, &tree, vm, 0, &vm.name.replace('/', "  ›  "), &mut cmds);
                        }
                        return;
                    }

                    let root_selected = self.selection == Selection::Folder(String::new());
                    let out = row(
                        ui,
                        &p,
                        0,
                        root_selected,
                        Leading::Icon(icons::HOUSE),
                        t!("All virtual machines"),
                        &self.vms.len().to_string(),
                        false,
                    );
                    if accept_drop(&out.response, "", &mut cmds) {
                        widgets::drop_outline(ui, &p, out.response.rect);
                    }
                    if out.response.clicked() {
                        cmds.push(Cmd::Select(Selection::Folder(String::new())));
                    }
                    out.response.context_menu(|ui| folder_menu(ui, tree.vms, "", &mut cmds));
                    folder_node(ui, &tree, &folder_tree, 0, &mut cmds);

                    // Empty space below the tree: right-click for top-level actions.
                    let rest = ui.allocate_response(ui.available_size().max(egui::vec2(0.0, 40.0)), Sense::click());
                    rest.context_menu(|ui| folder_menu(ui, tree.vms, "", &mut cmds));
                });
                self.cmds.extend(cmds);
            });
    }
}
