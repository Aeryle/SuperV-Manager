//! Templates: the list of saved starting points, and saving a virtual
//! machine as one.

use super::{Dialog, Outcome, button_row, footer, modal};
use crate::app::{App, Cmd, PickKind, PickTarget, Selection, widgets};
use crate::folders;
use crate::model::*;
use crate::templates::{self, Template, TemplateMode};
use crate::util::{fmt_bytes, fmt_date};
use eframe::egui::{self, Align, Layout, RichText};
use egui_phosphor::regular as icons;

const GRID_SPACING: [f32; 2] = [20.0, 9.0];

fn mode_icon(mode: TemplateMode) -> &'static str {
    match mode {
        TemplateMode::Config => icons::SLIDERS_HORIZONTAL,
        TemplateMode::Full => icons::COPY,
    }
}

fn mode_explanation(mode: TemplateMode) -> &'static str {
    match mode {
        TemplateMode::Config => t!("Only the settings, as if the New virtual machine form had been filled in. New virtual machines start with an empty disk."),
        TemplateMode::Full => t!("The settings and a copy of the disks, with everything installed on them. New virtual machines are copies; the template can be saved again later to update it."),
    }
}

struct Editing {
    /// The name the template had when editing began.
    original: String,
    name: String,
    description: String,
}

#[derive(Default)]
pub struct TemplatesForm {
    editing: Option<Editing>,
    /// The template whose deletion is being confirmed.
    deleting: Option<String>,
}

impl TemplatesForm {
    pub(super) fn show(&mut self, app: &mut App) -> Outcome {
        let p = app.palette;
        let ctx = app.ctx.clone();
        let list = app.templates.templates.clone();
        let problems = app.templates.problems.clone();
        let folder = app.current_folder();
        let mut cmds = Vec::new();
        let mut outcome = modal(&ctx, &p, "templates", icons::STACK, t!("Templates"), 660.0, true, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            widgets::hint(ui, &p, t!("A template is a starting point for new virtual machines. Save one from a virtual machine's menu, or from the Custom tab when creating one."));
            if list.is_empty() {
                widgets::empty_state(ui, &p, icons::STACK, t!("No templates yet"), t!("Right-click a virtual machine and choose Save as template…"));
            }
            let mut create_from = None;
            egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 260.0).clamp(160.0, 460.0)).show(ui, |ui| {
                for template in &list {
                    widgets::card_frame(&p).inner_margin(egui::Margin::symmetric(12, 9)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if matches!(&self.editing, Some(edit) if edit.original == template.name) {
                            let edit = self.editing.as_mut().expect("checked above");
                            let mut done = false;
                            egui::Grid::new(("edit-template", &template.name)).num_columns(2).spacing(GRID_SPACING).show(ui, |ui| {
                                ui.label(t!("Name"));
                                ui.add(egui::TextEdit::singleline(&mut edit.name).desired_width(360.0));
                                ui.end_row();
                                ui.label(t!("Description"));
                                ui.add(egui::TextEdit::multiline(&mut edit.description).desired_rows(2).desired_width(360.0));
                                ui.end_row();
                            });
                            let name = edit.name.trim().to_owned();
                            let taken = !name.eq_ignore_ascii_case(&edit.original) && list.iter().any(|t| t.name.eq_ignore_ascii_case(&name));
                            let problem = templates::name_problem(&name).or(taken.then(|| t!("Another template already has this name.")));
                            if let Some(problem) = problem {
                                ui.label(RichText::new(problem).size(12.5).color(p.warn));
                            }
                            ui.horizontal(|ui| {
                                if ui.add_enabled(problem.is_none(), widgets::primary(&p, t!("Save"))).clicked() {
                                    cmds.push(Cmd::DescribeTemplate(edit.original.clone(), name, edit.description.trim().to_owned()));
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
                        if self.deleting.as_deref() == Some(template.name.as_str()) {
                            let message = match template.mode {
                                TemplateMode::Config => t!("Delete the template \"{name}\"?", name = template.name),
                                TemplateMode::Full => t!(
                                    "Delete the template \"{name}\" and its copy of the disks ({size}) in {path}? Virtual machines already made from it are not affected.",
                                    name = template.name,
                                    size = fmt_bytes(template.size),
                                    path = template.path
                                ),
                            };
                            ui.add(egui::Label::new(message).wrap());
                            ui.horizontal(|ui| {
                                if ui.add(widgets::danger(&p, t!("Delete"))).clicked() {
                                    cmds.push(Cmd::DeleteTemplate(template.name.clone()));
                                    self.deleting = None;
                                }
                                if ui.button(t!("Cancel")).clicked() {
                                    self.deleting = None;
                                }
                            });
                            return;
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(mode_icon(template.mode)).size(20.0).color(p.accent));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&template.name).strong());
                                    let color = if template.mode == TemplateMode::Full { p.accent } else { p.text_dim };
                                    widgets::tag(ui, &p, template.mode.label(), color).on_hover_text(mode_explanation(template.mode));
                                });
                                ui.label(RichText::new(template.summary()).size(12.0).color(p.text_dim));
                                if !template.description.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(&template.description).size(12.5)).wrap());
                                }
                                let mut origin = t!("Saved on {date}", date = fmt_date(template.created));
                                if !template.source.is_empty() {
                                    origin = t!("{origin} from {source}", origin = origin, source = template.source);
                                }
                                ui.label(RichText::new(origin).size(11.5).color(p.text_dim));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button(icons::TRASH).on_hover_text(t!("Delete this template")).clicked() {
                                    self.deleting = Some(template.name.clone());
                                    self.editing = None;
                                }
                                if ui.button(icons::PENCIL_SIMPLE).on_hover_text(t!("Change the name or description")).clicked() {
                                    self.editing = Some(Editing {
                                        original: template.name.clone(),
                                        name: template.name.clone(),
                                        description: template.description.clone(),
                                    });
                                    self.deleting = None;
                                }
                                if ui.add(widgets::primary(&p, widgets::icon_text(icons::PLUS, t!("New VM")))).on_hover_text(t!("Create a virtual machine from this template")).clicked() {
                                    create_from = Some(template.name.clone());
                                }
                            });
                        });
                    });
                }
            });
            for problem in &problems {
                widgets::warning(ui, &p, &t!("A template file could not be read. {problem}", problem = problem));
            }
            let mut outcome = Outcome::Keep;
            ui.add_space(6.0);
            button_row(ui, |ui| {
                if ui.button(t!("Close")).clicked() {
                    outcome = Outcome::Close;
                }
            });
            if let Some(name) = create_from {
                cmds.push(Cmd::Dialog(Dialog::new_vm_from_template(&folder, app.host.as_ref(), &name)));
                outcome = Outcome::Close;
            }
            outcome
        });
        if cmds.iter().any(|cmd| matches!(cmd, Cmd::Dialog(_))) {
            outcome = Outcome::Close;
        }
        app.cmds.extend(cmds);
        outcome
    }
}

/// Saving a virtual machine as a template.
pub struct SaveTemplateForm {
    pub id: String,
    pub name: String,
    pub description: String,
    pub mode: TemplateMode,
    /// The folder the copies of full templates are kept in. Empty for the
    /// usual one.
    pub folder: String,
    focused: bool,
}

impl SaveTemplateForm {
    pub fn new(vm: &VmSummary) -> Self {
        Self {
            id: vm.id.clone(),
            name: folders::leaf(&vm.name),
            description: String::new(),
            mode: TemplateMode::Config,
            folder: String::new(),
            focused: false,
        }
    }

    /// The template this form describes, for a virtual machine with these
    /// settings. Full templates keep their copy under `default_folder`
    /// unless another folder was chosen.
    pub fn template(&self, vm: &VmSummary, details: &VmDetails, default_folder: &str) -> Template {
        let base = if self.folder.trim().is_empty() { default_folder } else { self.folder.trim() };
        Template {
            name: self.name.trim().to_owned(),
            description: self.description.trim().to_owned(),
            mode: self.mode,
            created: crate::util::now_unix(),
            spec: templates::spec_of(vm, details),
            path: match self.mode {
                TemplateMode::Config => String::new(),
                TemplateMode::Full => templates::copy_folder(base, &self.name),
            },
            size: 0,
            source: match self.mode {
                TemplateMode::Config => String::new(),
                TemplateMode::Full => vm.name.clone(),
            },
        }
    }

    pub(super) fn show(&mut self, app: &mut App) -> Outcome {
        let p = app.palette;
        let ctx = app.ctx.clone();
        let Some(vm) = app.vm(&self.id).cloned() else { return Outcome::Close };
        // The settings are read for the virtual machine that is shown.
        let details = if app.vm_view.id == self.id { app.vm_view.details.clone() } else { None };
        let default_folder = app.templates_folder();
        let existing = app.templates.find(&self.name).cloned();
        let busy = app.vm_busy(&self.id);
        let mut cmds = Vec::new();
        let title = t!("Save {name} as a template", name = folders::leaf(&vm.name));
        let outcome = modal(&ctx, &p, "save-template", icons::STACK, &title, 600.0, true, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            egui::Grid::new("save-template").num_columns(2).spacing(GRID_SPACING).show(ui, |ui| {
                ui.label(t!("Name"));
                let edit = ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(380.0));
                if !self.focused {
                    edit.request_focus();
                    self.focused = true;
                }
                ui.end_row();

                ui.label(t!("Description"));
                ui.add(egui::TextEdit::multiline(&mut self.description).desired_rows(2).desired_width(380.0).hint_text(t!("What it is for (optional)")));
                ui.end_row();

                ui.label(t!("Keep"));
                ui.vertical(|ui| {
                    for mode in [TemplateMode::Config, TemplateMode::Full] {
                        let label = match mode {
                            TemplateMode::Config => t!("The configuration only"),
                            TemplateMode::Full => t!("The whole virtual machine (full copy)"),
                        };
                        ui.radio_value(&mut self.mode, mode, widgets::icon_text(mode_icon(mode), label));
                    }
                    widgets::hint(ui, &p, mode_explanation(self.mode));
                });
                ui.end_row();

                if self.mode == TemplateMode::Full {
                    ui.label(t!("Copy kept in"));
                    ui.vertical(|ui| {
                        if widgets::path_field(ui, &mut self.folder, &default_folder, 340.0) {
                            cmds.push(Cmd::Pick(PickTarget::TemplateFolder, PickKind::Folder));
                        }
                        let disks: u64 = details
                            .as_ref()
                            .map(|d| d.disks.iter().filter_map(|disk| disk.vhd.as_ref()).map(|vhd| vhd.file_size).sum())
                            .unwrap_or(0);
                        if disks > 0 {
                            widgets::hint(ui, &p, &t!("Needs about {size} there. Checkpoints are not part of the copy.", size = fmt_bytes(disks)));
                        }
                    });
                    ui.end_row();
                }
            });

            let mut problem = templates::name_problem(&self.name).map(str::to_owned);
            if problem.is_none() && details.is_none() {
                problem = Some(t!("Reading the settings of the virtual machine…").to_owned());
            }
            if problem.is_none() && self.mode == TemplateMode::Full {
                if vm.state != VmState::Off {
                    problem = Some(t!("Shut the virtual machine down first: a full copy is made while it is off.").to_owned());
                } else if busy {
                    problem = Some(t!("Wait until the current operation on this virtual machine has finished.").to_owned());
                }
            }
            if let Some(problem) = &problem
                && !self.name.trim().is_empty()
            {
                ui.label(RichText::new(problem).size(12.5).color(p.warn));
            }
            if let Some(existing) = &existing
                && problem.is_none()
            {
                let text = match (existing.mode, self.mode) {
                    (TemplateMode::Full, TemplateMode::Full) => t!("The template \"{name}\" exists and is replaced, its copy of the disks included.", name = existing.name),
                    (TemplateMode::Full, TemplateMode::Config) => t!("The template \"{name}\" exists and is replaced. Its copy of the disks in {path} is deleted.", name = existing.name, path = existing.path),
                    _ => t!("The template \"{name}\" exists and is replaced.", name = existing.name),
                };
                widgets::warning(ui, &p, &text);
            }
            let confirm_text = if existing.is_some() { t!("Replace template") } else { t!("Save template") };
            let (confirm, cancel) = footer(ui, &p, confirm_text, problem.is_none(), false);
            if confirm && let Some(details) = &details {
                let mut template = self.template(&vm, details, &default_folder);
                match self.mode {
                    TemplateMode::Config => {
                        // A full copy that this replaces is no longer needed.
                        if let Some(old) = &existing
                            && old.mode == TemplateMode::Full
                            && !old.path.is_empty()
                        {
                            cmds.push(Cmd::Run(crate::backend::Action::DeleteTemplate { template: String::new(), path: old.path.clone() }));
                        }
                        cmds.push(Cmd::SaveTemplate(template));
                    }
                    TemplateMode::Full => {
                        // Saving again updates the copy where it already is.
                        let replace = existing.as_ref().is_some_and(|old| old.mode == TemplateMode::Full && !old.path.is_empty());
                        if let Some(old) = existing.as_ref().filter(|_| replace) {
                            template.path = old.path.clone();
                        }
                        cmds.push(Cmd::CaptureTemplate { id: vm.id.clone(), name: vm.name.clone(), template, replace });
                    }
                }
            }
            if confirm || cancel { Outcome::Close } else { Outcome::Keep }
        });
        app.cmds.extend(cmds);
        outcome
    }
}

impl Dialog {
    /// Opens the dialog to save `vm` as a template. The virtual machine is
    /// selected too, so that its settings are at hand.
    pub fn save_template(vm: &VmSummary) -> Vec<Cmd> {
        vec![
            Cmd::Select(Selection::Vm(vm.id.clone())),
            Cmd::Dialog(Dialog::SaveTemplate(SaveTemplateForm::new(vm))),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::GB;

    #[test]
    fn a_saved_virtual_machine_becomes_the_right_kind_of_template() {
        let vm = VmSummary { id: "1".into(), name: "Lab/Web 01".into(), memory_startup: 4 * GB, ..Default::default() };
        let mut details = VmDetails { generation: 2, ..Default::default() };
        details.processor.count = 6;
        details.memory.startup = 4 * GB;
        let mut form = SaveTemplateForm::new(&vm);
        assert_eq!(form.name, "Web 01");

        let config = form.template(&vm, &details, r"D:\Templates");
        assert_eq!(config.mode, TemplateMode::Config);
        assert_eq!((config.path.as_str(), config.source.as_str()), ("", ""));
        assert_eq!(config.spec.processor_count, 6);
        assert_eq!(config.spec.name, "", "a template has no machine name of its own");

        form.mode = TemplateMode::Full;
        form.name = " Web: base ".into();
        let full = form.template(&vm, &details, r"D:\Templates");
        assert_eq!(full.name, "Web: base");
        assert_eq!(full.path, r"D:\Templates\Web_ base");
        assert_eq!(full.source, "Lab/Web 01");
        // Another folder can be chosen for the copy.
        form.folder = r"E:\Big".into();
        assert_eq!(form.template(&vm, &details, r"D:\Templates").path, r"E:\Big\Web_ base");
    }
}
