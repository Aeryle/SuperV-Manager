//! Virtual switches: the list, switches that belong to a folder, and
//! bringing everything back to a simple standard set.

use super::{Dialog, Outcome, button_row, footer, modal};
use crate::app::theme::Palette;
use crate::app::{App, Cmd, widgets};
use crate::backend::Action;
use crate::model::*;
use eframe::egui::{self, Align, Layout, RichText, Ui};
use egui_phosphor::regular as icons;
use std::collections::HashSet;

const GRID_SPACING: [f32; 2] = [20.0, 9.0];

/// What a switch is for, in plain words. Hyper-V's own terms (external,
/// internal, private) say little about what a virtual machine can reach.
pub fn purpose(switch: &VSwitch) -> (&'static str, String) {
    if switch.is_default() {
        return (
            t!("Internet"),
            t!("Shares this PC's internet connection with the virtual machines. Windows provides it (\"Default Switch\").").to_owned(),
        );
    }
    match switch.kind {
        SwitchKind::External if switch.net_adapter.is_empty() => (switch.kind.label(), switch.kind.description().to_owned()),
        SwitchKind::External => (
            switch.kind.label(),
            t!("Virtual machines appear on your network like computers of their own, through {adapter}.", adapter = switch.net_adapter),
        ),
        kind => match switch.owner() {
            Some(owner) => (
                kind.label(),
                t!("{owner} made this switch for its own use. It is left as it is here: without it, {owner} loses its network.", owner = owner),
            ),
            None => (kind.label(), kind.description().to_owned()),
        },
    }
}

fn kind_color(p: &Palette, switch: &VSwitch) -> egui::Color32 {
    match switch.kind {
        _ if switch.is_default() => p.running,
        SwitchKind::External => p.running,
        SwitchKind::Internal => p.accent,
        SwitchKind::Private => p.text_dim,
    }
}

/// What the scope of a switch is called in lists.
pub fn scope_label(folder: &str) -> String {
    if folder.is_empty() { t!("Everywhere").to_owned() } else { folder.to_owned() }
}

/// A drop-down to choose the folder a switch belongs to.
fn scope_combo(ui: &mut Ui, id: &str, folder: &mut String, folders: &[String]) {
    egui::ComboBox::from_id_salt(id)
        .width(240.0)
        .selected_text(scope_label(folder))
        .show_ui(ui, |ui| {
            if ui.selectable_label(folder.is_empty(), t!("Everywhere")).clicked() {
                folder.clear();
            }
            for path in folders {
                if ui.selectable_label(folder == path, path).clicked() {
                    *folder = path.clone();
                }
            }
        });
}

/// The name of a switch as lists show it, with its folder if it has one.
pub fn display_name(switch: &VSwitch) -> String {
    let folder = switch.folder();
    if switch.is_default() {
        t!("Internet (Default Switch)").to_owned()
    } else if folder.is_empty() {
        switch.name.clone()
    } else {
        t!("{name}  (folder {folder})", name = switch.name, folder = folder)
    }
}

struct Editing {
    id: String,
    name: String,
    folder: String,
}

pub struct SwitchesForm {
    pub new_name: String,
    pub new_kind: SwitchKind,
    pub new_adapter: String,
    pub allow_management_os: bool,
    /// The folder a new switch will belong to. Empty for everywhere.
    pub new_folder: String,
    editing: Option<Editing>,
}

impl Default for SwitchesForm {
    fn default() -> Self {
        Self {
            new_name: String::new(),
            new_kind: SwitchKind::Internal,
            new_adapter: String::new(),
            allow_management_os: true,
            new_folder: String::new(),
            editing: None,
        }
    }
}

impl SwitchesForm {
    /// Opens the dialog ready to create a switch for one folder.
    pub fn for_folder(folder: &str) -> Self {
        Self {
            new_folder: folder.to_owned(),
            new_kind: SwitchKind::Private,
            ..Self::default()
        }
    }

    fn row(&mut self, ui: &mut Ui, p: &Palette, switch: &VSwitch, folders: &[String], cmds: &mut Vec<Cmd>) {
        widgets::card_frame(p).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if matches!(&self.editing, Some(edit) if edit.id == switch.id) {
                let edit = self.editing.as_mut().expect("checked above");
                let mut done = false;
                egui::Grid::new(("edit-switch", &switch.id)).num_columns(2).spacing(GRID_SPACING).show(ui, |ui| {
                    ui.label(t!("Name"));
                    ui.add(egui::TextEdit::singleline(&mut edit.name).desired_width(300.0));
                    ui.end_row();
                    ui.label(t!("Available in"));
                    scope_combo(ui, "edit-switch-scope", &mut edit.folder, folders);
                    ui.end_row();
                });
                let old_folder = switch.folder();
                if edit.folder != old_folder && !edit.folder.is_empty() {
                    widgets::hint(ui, p, t!("Virtual machines outside that folder are disconnected from this switch."));
                }
                ui.horizontal(|ui| {
                    let name = edit.name.trim().to_owned();
                    if ui.add_enabled(!name.is_empty(), widgets::primary(p, t!("Save"))).clicked() {
                        if name != switch.name {
                            cmds.push(Cmd::Run(Action::RenameSwitch { id: switch.id.clone(), name: switch.name.clone(), new_name: name.clone() }));
                        }
                        if edit.folder != old_folder {
                            cmds.push(Cmd::Run(Action::SetSwitchNotes {
                                id: switch.id.clone(),
                                name,
                                notes: notes_with_folder(&switch.notes, &edit.folder),
                            }));
                        }
                        done = true;
                    }
                    if ui.button(t!("Cancel")).clicked() {
                        done = true;
                    }
                });
                if done {
                    self.editing = None;
                }
                return;
            }
            ui.horizontal(|ui| {
                let (kind, description) = purpose(switch);
                ui.label(RichText::new(icons::SHARE_NETWORK).size(18.0).color(p.accent));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    // Leave the two buttons on the right their room.
                    ui.set_max_width((ui.available_width() - 96.0).max(120.0));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&switch.name).strong());
                        widgets::tag(ui, p, kind, kind_color(p, switch)).on_hover_text(t!(
                            "In Hyper-V's own words: {term} switch.",
                            term = switch.kind.hyperv_term()
                        ));
                        let folder = switch.folder();
                        if !folder.is_empty() {
                            widgets::tag(ui, p, &widgets::icon_text(icons::FOLDER_SIMPLE, &folder), p.warn)
                                .on_hover_text(t!("Only virtual machines in this folder, or in a folder inside it, can use this switch."));
                        }
                    });
                    ui.add(egui::Label::new(RichText::new(description).size(12.0).color(p.text_dim)).wrap());
                    let notes = switch.user_notes();
                    if !notes.is_empty() && !switch.is_default() {
                        ui.add(egui::Label::new(RichText::new(notes).size(12.0).italics().color(p.text_dim)).wrap());
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Windows recreates its own switch, and other programs
                    // depend on theirs: those cannot be changed here.
                    let builtin = switch.is_protected();
                    let whose = t!("This switch belongs to {owner} and cannot be changed here.", owner = switch.owner().unwrap_or_default());
                    if ui
                        .add_enabled(!builtin, egui::Button::new(icons::TRASH))
                        .on_hover_text(t!("Remove this switch"))
                        .on_disabled_hover_text(&whose)
                        .clicked()
                    {
                        cmds.push(Cmd::Dialog(Dialog::confirm(
                            t!("Remove virtual switch"),
                            t!("Remove the switch \"{name}\"? Virtual machines connected to it lose their network connection.", name = switch.name),
                            t!("Remove"),
                            true,
                            Action::RemoveSwitch { id: switch.id.clone(), name: switch.name.clone() },
                        )));
                    }
                    if ui
                        .add_enabled(!builtin, egui::Button::new(icons::PENCIL_SIMPLE))
                        .on_hover_text(t!("Rename, or change where it can be used"))
                        .on_disabled_hover_text(&whose)
                        .clicked()
                    {
                        self.editing = Some(Editing {
                            id: switch.id.clone(),
                            name: switch.name.clone(),
                            folder: switch.folder(),
                        });
                    }
                });
            });
        });
    }

    pub(super) fn show(&mut self, app: &mut App) -> Outcome {
        let p = app.palette;
        let ctx = app.ctx.clone();
        let switches = app.switches.clone();
        let adapters = app.net_adapters.clone();
        let folders = app.folder_tree().all_paths();
        let mut cmds = Vec::new();
        let outcome = modal(&ctx, &p, "switches", icons::NETWORK, t!("Virtual switches"), 660.0, true, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            if switches.is_empty() {
                ui.label(RichText::new(t!("No virtual switch exists yet.")).color(p.text_dim));
            }
            egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 430.0).clamp(150.0, 320.0)).show(ui, |ui| {
                for switch in &switches {
                    self.row(ui, &p, switch, &folders, &mut cmds);
                }
            });

            ui.separator();
            ui.label(RichText::new(t!("Create a switch")).strong());
            egui::Grid::new("new-switch").num_columns(2).spacing(GRID_SPACING).show(ui, |ui| {
                ui.label(t!("Name"));
                ui.add(egui::TextEdit::singleline(&mut self.new_name).hint_text(t!("Lab network")).desired_width(300.0));
                ui.end_row();

                ui.label(t!("Reaches"));
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        for kind in SwitchKind::ALL {
                            ui.selectable_value(&mut self.new_kind, kind, kind.label());
                        }
                    });
                    widgets::hint(ui, &p, self.new_kind.description());
                });
                ui.end_row();

                if self.new_kind == SwitchKind::External {
                    ui.label(t!("Adapter"));
                    ui.vertical(|ui| {
                        let selected = adapters
                            .iter()
                            .find(|a| a.name == self.new_adapter)
                            .map(|a| format!("{} ({})", a.name, a.description))
                            .unwrap_or_else(|| t!("Choose a network adapter").to_owned());
                        egui::ComboBox::from_id_salt("new-switch-adapter").width(400.0).selected_text(selected).show_ui(ui, |ui| {
                            for adapter in &adapters {
                                let label = format!("{} ({})  ·  {}", adapter.name, adapter.description, adapter.status);
                                ui.selectable_value(&mut self.new_adapter, adapter.name.clone(), label);
                            }
                        });
                        ui.checkbox(&mut self.allow_management_os, t!("Let this computer keep using the adapter"));
                    });
                    ui.end_row();
                }

                ui.label(t!("Available in"));
                ui.vertical(|ui| {
                    scope_combo(ui, "new-switch-scope", &mut self.new_folder, &folders);
                    if self.new_folder.is_empty() {
                        widgets::hint(ui, &p, t!("Every virtual machine can use this switch."));
                    } else {
                        widgets::hint(ui, &p, t!("Only virtual machines in this folder, or in a folder inside it, can use this switch."));
                    }
                });
                ui.end_row();
            });
            if self.new_kind == SwitchKind::External {
                widgets::warning(ui, &p, t!("Creating a bridged switch briefly interrupts this computer's network connection on that adapter."));
            }
            let name = self.new_name.trim().to_owned();
            let taken = switches.iter().any(|s| s.name.eq_ignore_ascii_case(&name));
            if taken {
                ui.label(RichText::new(t!("A switch with this name already exists.")).size(12.5).color(p.warn));
            }
            let ready = !name.is_empty() && !taken && (self.new_kind != SwitchKind::External || !self.new_adapter.is_empty());
            let mut outcome = Outcome::Keep;
            ui.add_space(6.0);
            button_row(ui, |ui| {
                if ui.button(t!("Close")).clicked() {
                    outcome = Outcome::Close;
                }
                if ui.add_enabled(ready, widgets::primary(&p, widgets::icon_text(icons::PLUS, t!("Create switch")))).clicked() {
                    cmds.push(Cmd::Run(Action::CreateSwitch {
                        name,
                        kind: self.new_kind,
                        net_adapter: if self.new_kind == SwitchKind::External { self.new_adapter.clone() } else { String::new() },
                        allow_management_os: self.allow_management_os,
                        folder: self.new_folder.clone(),
                    }));
                    self.new_name.clear();
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if ui
                        .button(widgets::icon_text(icons::ARROW_COUNTER_CLOCKWISE, t!("Reset to defaults…")))
                        .on_hover_text(t!("Go back to a simple, clearly named set of switches"))
                        .clicked()
                    {
                        cmds.push(Cmd::Dialog(Dialog::ResetSwitches(ResetSwitchesForm::new(&switches))));
                    }
                });
            });
            outcome
        });
        // A confirmation replaces this dialog; everything else keeps it open.
        app.cmds.extend(cmds);
        outcome
    }
}

/// The switches every PC gets back after a reset, besides the one Windows
/// provides for internet access. Their names are the same in every
/// language, so that a reset recognises them whatever language made them.
pub fn standard_switches() -> Vec<(String, SwitchKind)> {
    vec![
        ("This PC only".to_owned(), SwitchKind::Internal),
        ("Isolated".to_owned(), SwitchKind::Private),
    ]
}

/// Which of `switches` a reset leaves alone: Windows' own, those other
/// programs made for themselves (WSL's, for one), and those that already
/// are the standard ones.
fn is_standard(switch: &VSwitch, standard: &[(String, SwitchKind)]) -> bool {
    switch.is_protected()
        || (switch.folder().is_empty() && standard.iter().any(|(name, kind)| *name == switch.name && *kind == switch.kind))
}

pub struct ResetSwitchesForm {
    /// Ids of the switches that will be removed.
    remove: HashSet<String>,
    reconnect: bool,
}

impl ResetSwitchesForm {
    pub fn new(switches: &[VSwitch]) -> Self {
        let standard = standard_switches();
        Self {
            remove: switches
                .iter()
                .filter(|s| !is_standard(s, &standard))
                .map(|s| s.id.clone())
                .collect(),
            reconnect: true,
        }
    }

    /// The action this form stands for right now.
    pub fn action(&self, switches: &[VSwitch]) -> Action {
        let standard = standard_switches();
        let internet = switches.iter().find(|s| s.is_default()).map(|s| s.name.clone()).unwrap_or_default();
        Action::ResetSwitches {
            remove: switches
                .iter()
                .filter(|s| self.remove.contains(&s.id) && !is_standard(s, &standard))
                .map(|s| (s.id.clone(), s.name.clone()))
                .collect(),
            ensure: standard,
            reconnect_to: if self.reconnect { internet } else { String::new() },
        }
    }

    pub(super) fn show(&mut self, app: &mut App) -> Outcome {
        let p = app.palette;
        let ctx = app.ctx.clone();
        let switches = app.switches.clone();
        let standard = standard_switches();
        let has_internet = switches.iter().any(|s| s.is_default());
        let mut cmds = Vec::new();
        let outcome = modal(&ctx, &p, "reset-switches", icons::ARROW_COUNTER_CLOCKWISE, t!("Reset virtual switches"), 600.0, true, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.add(egui::Label::new(t!("This brings the virtual switches back to three clearly named ones:")).wrap());
            let line = |ui: &mut Ui, name: &str, what: &str, state: &str| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icons::SHARE_NETWORK).color(p.accent));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(name).strong());
                            ui.label(RichText::new(state).size(12.0).color(p.text_dim));
                        });
                        ui.add(egui::Label::new(RichText::new(what).size(12.0).color(p.text_dim)).wrap());
                    });
                });
            };
            line(
                ui,
                t!("Internet"),
                t!("Shares this PC's internet connection with the virtual machines. Windows provides it (\"Default Switch\")."),
                if has_internet { t!("stays as it is") } else { t!("not available on this PC") },
            );
            for (name, kind) in &standard {
                let exists = switches.iter().any(|s| s.name == *name && s.kind == *kind && s.folder().is_empty());
                line(ui, name, kind.description(), if exists { t!("already there") } else { t!("will be created") });
            }

            // Said out loud, so that nobody wonders why they are still there.
            let foreign: Vec<String> = switches
                .iter()
                .filter(|s| !s.is_default())
                .filter_map(|s| {
                    let owner = s.owner()?;
                    // "WSL (Hyper-V firewall)" already says whose it is.
                    Some(if s.name.starts_with(owner) { s.name.clone() } else { t!("{name} ({owner})", name = s.name, owner = owner) })
                })
                .collect();
            if !foreign.is_empty() {
                widgets::hint(ui, &p, &t!("Left as they are, because other programs depend on them: {switches}", switches = foreign.join(", ")));
            }

            let others: Vec<&VSwitch> = switches.iter().filter(|s| !is_standard(s, &standard)).collect();
            if others.is_empty() {
                widgets::info(ui, &p, t!("There are no other switches to remove."));
            } else {
                ui.separator();
                ui.label(RichText::new(t!("Remove these switches")).strong());
                egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                    for switch in &others {
                        let mut remove = self.remove.contains(&switch.id);
                        let (kind, _) = purpose(switch);
                        let folder = switch.folder();
                        let detail = if folder.is_empty() { kind.to_owned() } else { t!("{kind}, folder {folder}", kind = kind, folder = folder) };
                        if ui.checkbox(&mut remove, format!("{}  ·  {detail}", switch.name)).changed() {
                            if remove {
                                self.remove.insert(switch.id.clone());
                            } else {
                                self.remove.remove(&switch.id);
                            }
                        }
                    }
                });
                let removing: Vec<&&VSwitch> = others.iter().filter(|s| self.remove.contains(&s.id)).collect();
                ui.add_enabled_ui(has_internet && !removing.is_empty(), |ui| {
                    ui.checkbox(&mut self.reconnect, t!("Connect their virtual machines to Internet instead"));
                });
                if !removing.is_empty() && !(self.reconnect && has_internet) {
                    widgets::warning(ui, &p, t!("Virtual machines on the removed switches lose their network connection."));
                }
                if removing.iter().any(|s| s.kind == SwitchKind::External) {
                    widgets::warning(ui, &p, t!("Removing a bridged switch gives its network adapter back to this PC. The PC's own connection on that adapter is interrupted for a moment."));
                }
            }
            let (confirm, cancel) = footer(ui, &p, t!("Reset switches"), true, true);
            if confirm {
                cmds.push(Cmd::Run(self.action(&switches)));
                cmds.push(Cmd::Dialog(Dialog::switches()));
            }
            if cancel {
                cmds.push(Cmd::Dialog(Dialog::switches()));
            }
            if confirm || cancel { Outcome::Close } else { Outcome::Keep }
        });
        app.cmds.extend(cmds);
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn switch(id: &str, name: &str, kind: SwitchKind, notes: &str) -> VSwitch {
        VSwitch {
            id: id.into(),
            name: name.into(),
            kind,
            notes: notes.into(),
            ..VSwitch::default()
        }
    }

    #[test]
    fn a_reset_keeps_the_standard_switches_and_removes_the_rest() {
        let switches = [
            switch(DEFAULT_SWITCH_ID, "Default Switch", SwitchKind::Internal, ""),
            switch("1", "Isolated", SwitchKind::Private, ""),
            switch("2", "Office LAN", SwitchKind::External, ""),
            switch("3", "Lab net", SwitchKind::Private, "[Super-V folder: Lab]"),
            // Same name as a standard switch, but of a folder: not standard.
            switch("4", "This PC only", SwitchKind::Internal, "[Super-V folder: Lab]"),
        ];
        let mut form = ResetSwitchesForm::new(&switches);
        let Action::ResetSwitches { remove, ensure, reconnect_to } = form.action(&switches) else { panic!() };
        let ids: Vec<&str> = remove.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["2", "3", "4"]);
        assert_eq!(ensure, [("This PC only".to_owned(), SwitchKind::Internal), ("Isolated".to_owned(), SwitchKind::Private)]);
        assert_eq!(reconnect_to, "Default Switch");

        // Unticked switches stay; without the option nothing is reconnected.
        form.remove.remove("2");
        form.reconnect = false;
        let Action::ResetSwitches { remove, reconnect_to, .. } = form.action(&switches) else { panic!() };
        assert_eq!(remove.len(), 2);
        assert_eq!(reconnect_to, "");
        // Windows' own switch can never end up in the list.
        form.remove.insert(DEFAULT_SWITCH_ID.to_owned());
        let Action::ResetSwitches { remove, .. } = form.action(&switches) else { panic!() };
        assert!(remove.iter().all(|(id, _)| id != DEFAULT_SWITCH_ID));
    }

    #[test]
    fn a_reset_leaves_the_switches_of_other_programs_alone() {
        let mut sandbox = switch("7", "8C2E0B5D-1F2A-4C6B-9D3E-5A7B9C1D2E3F", SwitchKind::Internal, "");
        sandbox.managed_by = "Windows".into();
        let switches = [
            switch(DEFAULT_SWITCH_ID, "Default Switch", SwitchKind::Internal, ""),
            // What the Windows Subsystem for Linux makes for itself, under
            // either of the names it has used.
            switch("5", "WSL (Hyper-V firewall)", SwitchKind::Internal, ""),
            switch("6", "WSL", SwitchKind::Internal, ""),
            sandbox,
            switch("2", "Office LAN", SwitchKind::External, ""),
        ];
        let mut form = ResetSwitchesForm::new(&switches);
        let ids = |form: &ResetSwitchesForm| -> Vec<String> {
            let Action::ResetSwitches { remove, .. } = form.action(&switches) else { panic!() };
            remove.into_iter().map(|(id, _)| id).collect()
        };
        assert_eq!(ids(&form), ["2"]);
        // Not even when they are put on the list by force.
        for id in ["5", "6", "7"] {
            form.remove.insert(id.to_owned());
        }
        assert_eq!(ids(&form), ["2"]);

        assert_eq!(switches[1].owner(), Some("WSL"));
        assert_eq!(switches[2].owner(), Some("WSL"));
        assert_eq!(switches[3].owner(), Some("Windows"));
        assert_eq!(switches[4].owner(), None);
        for foreign in &switches[1..4] {
            assert!(foreign.is_protected());
            assert!(purpose(foreign).1.contains("made this switch for its own use"), "{}", foreign.name);
        }
        // A name that only resembles it is an ordinary switch.
        assert!(!switch("8", "WSLab", SwitchKind::Private, "").is_protected());
        assert!(!switch("9", "My WSL (test)", SwitchKind::Private, "").is_protected());
    }

    #[test]
    fn switches_are_described_by_what_they_reach() {
        let internet = switch(DEFAULT_SWITCH_ID, "Default Switch", SwitchKind::Internal, "");
        assert_eq!(purpose(&internet).0, "Internet");
        assert_eq!(display_name(&internet), "Internet (Default Switch)");
        let lab = switch("3", "Lab net", SwitchKind::Private, "[Super-V folder: Lab/Web]");
        assert_eq!(purpose(&lab).0, "Isolated");
        assert_eq!(display_name(&lab), "Lab net  (folder Lab/Web)");
        let mut bridged = switch("2", "Office", SwitchKind::External, "");
        bridged.net_adapter = "Intel I226-V".into();
        assert_eq!(purpose(&bridged).0, "Bridged");
        assert_eq!(purpose(&switch("5", "Mine", SwitchKind::Internal, "")).0, "This PC only");
        assert!(purpose(&bridged).1.contains("Intel I226-V"));
        assert_eq!(scope_label(""), "Everywhere");
        assert_eq!(scope_label("Lab"), "Lab");
    }
}
