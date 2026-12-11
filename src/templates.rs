//! Templates: saved starting points for new virtual machines.
//!
//! There are two kinds. A *configuration* template is only the settings of
//! the "New virtual machine" form, as if someone had filled it in: the new
//! machine starts with an empty disk. A *full* template also holds a copy
//! of a virtual machine's disks, with everything that was installed on it;
//! a new machine made from it is a copy of that machine.
//!
//! Each template is one small JSON file in the settings folder. The disks
//! of a full template live in a folder of their own, which the file points
//! to.

use crate::model::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TemplateMode {
    /// The settings only.
    #[default]
    Config,
    /// The settings and a copy of the disks.
    Full,
}

impl TemplateMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Config => t!("Configuration"),
            Self::Full => t!("Full copy"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Template {
    pub name: String,
    pub description: String,
    pub mode: TemplateMode,
    /// When it was saved, in seconds since 1970.
    pub created: i64,
    /// What a new virtual machine gets. The name is filled in when one is
    /// created; answers for an unattended setup are never part of it.
    pub spec: NewVmSpec,
    /// Full templates: the folder with the copy, its size, and the name of
    /// the virtual machine it was made from.
    pub path: String,
    pub size: u64,
    pub source: String,
}

impl Template {
    /// The settings for a new virtual machine called `name` in `folder`.
    pub fn spec_for(&self, folder: &str, name: &str) -> NewVmSpec {
        NewVmSpec {
            name: crate::folders::join(&crate::folders::normalize(folder), name.trim()),
            unattend: None,
            ..self.spec.clone()
        }
    }

    /// One line that says what a machine made from this gets.
    pub fn summary(&self) -> String {
        let spec = &self.spec;
        let mut parts = vec![
            if spec.processor_count == 1 {
                t!("1 processor").to_owned()
            } else {
                t!("{count} processors", count = spec.processor_count)
            },
            t!("{size} memory", size = crate::util::fmt_bytes(spec.memory_startup)),
        ];
        match (&spec.disk, self.mode) {
            (_, TemplateMode::Full) if self.size > 0 => {
                parts.push(t!("{size} on disk", size = crate::util::fmt_bytes(self.size)));
            }
            (NewDisk::Create { size }, TemplateMode::Config) => {
                parts.push(t!("{size} disk", size = crate::util::fmt_bytes(*size)));
            }
            _ => {}
        }
        if spec.tpm {
            parts.push(t!("TPM").to_owned());
        }
        parts.join(" · ")
    }
}

/// The settings a virtual machine has now, as a starting point for others.
pub fn spec_of(vm: &VmSummary, details: &VmDetails) -> NewVmSpec {
    let disk = details
        .disks
        .iter()
        .find_map(|disk| disk.vhd.as_ref())
        .map(|vhd| NewDisk::Create { size: vhd.size.max(crate::util::GB) })
        .unwrap_or(NewDisk::None);
    let iso_path = details
        .dvds
        .iter()
        .map(|dvd| dvd.path.as_str())
        .find(|path| !path.is_empty() && !crate::media::is_setup_disc(path))
        .unwrap_or_default()
        .to_owned();
    NewVmSpec {
        name: String::new(),
        generation: details.generation.max(1),
        processor_count: details.processor.count.max(1),
        memory_startup: details.memory.startup.max(vm.memory_startup),
        dynamic_memory: details.memory.dynamic,
        switch_name: details.nics.first().map(|nic| nic.switch_name.clone()).unwrap_or_default(),
        base_path: String::new(),
        disk,
        iso_path,
        secure_boot: details.firmware.secure_boot,
        secure_boot_template: details.firmware.secure_boot_template.clone(),
        tpm: details.security.tpm_enabled,
        nested_virtualization: details.processor.nested_virtualization,
        automatic_checkpoints: details.general.automatic_checkpoints,
        start_after_creation: false,
        unattend: None,
    }
}

/// A file name for a template: its name without anything a file system
/// could object to.
fn file_stem(name: &str) -> String {
    let stem: String = name
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') { c } else { '_' })
        .collect();
    let stem = stem.trim_matches([' ', '.']).to_owned();
    if stem.is_empty() { "template".to_owned() } else { stem }
}

/// Why `name` cannot be the name of a template. `None` if it can.
pub fn name_problem(name: &str) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() {
        Some(t!("Give the template a name."))
    } else if name.chars().count() > 60 {
        Some(t!("That name is too long."))
    } else {
        None
    }
}

/// The folder a full template's copy goes to, inside `base`.
pub fn copy_folder(base: &str, name: &str) -> String {
    crate::util::join_path(base, &file_stem(name))
}

/// The templates there are, and where they are kept.
#[derive(Default)]
pub struct Store {
    /// `None` keeps everything in memory (demo sessions, tests).
    dir: Option<PathBuf>,
    pub templates: Vec<Template>,
    /// Files that could not be read, with the reason.
    pub problems: Vec<String>,
}

impl Store {
    pub fn load(dir: Option<PathBuf>) -> Self {
        let mut store = Self {
            dir,
            ..Self::default()
        };
        let Some(dir) = &store.dir else { return store };
        let Ok(entries) = std::fs::read_dir(dir) else { return store };
        for path in entries.flatten().map(|entry| entry.path()) {
            if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json")) {
                continue;
            }
            let read = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|text| serde_json::from_str::<Template>(&text).map_err(|e| e.to_string()));
            match read {
                Ok(template) if !template.name.trim().is_empty() => store.templates.push(template),
                Ok(_) => store.problems.push(format!("{}: no name", path.display())),
                Err(e) => store.problems.push(format!("{}: {e}", path.display())),
            }
        }
        store.sort();
        store
    }

    /// A few templates to look at in a demo session.
    pub fn demo() -> Self {
        let spec = |cpus, memory_gb: u64, disk_gb: u64, windows: bool| NewVmSpec {
            processor_count: cpus,
            memory_startup: memory_gb * crate::util::GB,
            disk: NewDisk::Create { size: disk_gb * crate::util::GB },
            secure_boot_template: if windows { "MicrosoftWindows" } else { "MicrosoftUEFICertificateAuthority" }.into(),
            tpm: windows,
            switch_name: DEFAULT_SWITCH_NAME.into(),
            ..NewVmSpec::default()
        };
        let mut store = Self::default();
        store.templates = vec![
            Template {
                name: "Build agent".into(),
                description: "Windows 11 with the toolchain installed, ready to join the pool.".into(),
                mode: TemplateMode::Full,
                created: crate::util::now_unix() - 9 * 86_400,
                spec: spec(8, 16, 127, true),
                path: r"C:\Hyper-V\Templates\Build agent".into(),
                size: 38 * crate::util::GB,
                source: "Build/Agent 01".into(),
            },
            Template {
                name: "Small Linux server".into(),
                description: "Two processors, 2 GB, a 32 GB disk. Install from any ISO.".into(),
                mode: TemplateMode::Config,
                created: crate::util::now_unix() - 40 * 86_400,
                spec: spec(2, 2, 32, false),
                ..Template::default()
            },
        ];
        store.sort();
        store
    }

    fn sort(&mut self) {
        self.templates.sort_by_key(|t| t.name.to_lowercase());
    }

    pub fn find(&self, name: &str) -> Option<&Template> {
        let name = name.trim();
        self.templates.iter().find(|t| t.name.eq_ignore_ascii_case(name))
    }

    fn file_of(dir: &Path, name: &str) -> PathBuf {
        dir.join(format!("{}.json", file_stem(name)))
    }

    /// Adds a template, replacing one of the same name.
    pub fn save(&mut self, mut template: Template) -> Result<(), String> {
        template.name = template.name.trim().to_owned();
        template.spec.name.clear();
        template.spec.unattend = None;
        template.spec.start_after_creation = false;
        if let Some(problem) = name_problem(&template.name) {
            return Err(problem.to_owned());
        }
        if let Some(dir) = &self.dir {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let text = serde_json::to_string_pretty(&template).map_err(|e| e.to_string())?;
            let path = Self::file_of(dir, &template.name);
            // "base" replaces "Base", also where file names tell them apart.
            if let Some(previous) = self.templates.iter().find(|t| t.name.eq_ignore_ascii_case(&template.name)) {
                let old = Self::file_of(dir, &previous.name);
                if old != path {
                    let _ = std::fs::remove_file(old);
                }
            }
            std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        self.templates.retain(|t| !t.name.eq_ignore_ascii_case(&template.name));
        self.templates.push(template);
        self.sort();
        Ok(())
    }

    /// Forgets a template. The copy of a full template is deleted
    /// separately, by the backend.
    pub fn remove(&mut self, name: &str) -> Result<(), String> {
        if let Some(dir) = &self.dir {
            let path = Self::file_of(dir, name);
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        self.templates.retain(|t| !t.name.eq_ignore_ascii_case(name.trim()));
        Ok(())
    }

    /// Changes the name and description of a template.
    pub fn describe(&mut self, name: &str, new_name: &str, description: &str) -> Result<(), String> {
        let Some(mut template) = self.find(name).cloned() else {
            return Err(t!("That template no longer exists.").to_owned());
        };
        let new_name = new_name.trim();
        if !new_name.eq_ignore_ascii_case(name) && self.find(new_name).is_some() {
            return Err(t!("A template called {name} already exists.", name = new_name));
        }
        template.name = new_name.to_owned();
        template.description = description.trim().to_owned();
        self.remove(name)?;
        self.save(template)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::GB;

    fn sample(name: &str, mode: TemplateMode) -> Template {
        Template {
            name: name.to_owned(),
            mode,
            created: 1_796_860_800,
            spec: NewVmSpec {
                name: "Lab/Old name".into(),
                processor_count: 6,
                memory_startup: 8 * GB,
                start_after_creation: true,
                unattend: Some(Unattend {
                    os: UnattendOs::WindowsPro,
                    user: "sam".into(),
                    password: "secret".into(),
                    computer_name: "PC".into(),
                    media_language: String::new(),
                    locale: String::new(),
                    time_zone: String::new(),
                }),
                ..NewVmSpec::default()
            },
            ..Template::default()
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("superv-templates-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn templates_survive_a_restart_without_names_or_passwords() {
        let dir = scratch("roundtrip");
        let mut store = Store::load(Some(dir.clone()));
        assert!(store.templates.is_empty());
        store.save(sample("  Web server ", TemplateMode::Config)).unwrap();
        store.save(sample("Agent: build/01", TemplateMode::Full)).unwrap();

        let text = std::fs::read_to_string(dir.join("Web server.json")).unwrap();
        assert!(!text.contains("secret") && !text.contains("sam"), "{text}");
        assert!(dir.join("Agent_ build_01.json").exists());

        let again = Store::load(Some(dir.clone()));
        assert_eq!(again.templates.len(), 2);
        let web = again.find("web SERVER").unwrap();
        assert_eq!(web.name, "Web server");
        assert_eq!(web.spec.processor_count, 6);
        assert_eq!(web.spec.name, "");
        assert_eq!(web.spec.unattend, None);
        assert!(!web.spec.start_after_creation);
        assert_eq!(again.find("Agent: build/01").unwrap().mode, TemplateMode::Full);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saving_under_the_same_name_replaces() {
        let dir = scratch("replace");
        let mut store = Store::load(Some(dir.clone()));
        store.save(sample("Base", TemplateMode::Config)).unwrap();
        let mut newer = sample("base", TemplateMode::Full);
        newer.spec.processor_count = 2;
        store.save(newer).unwrap();
        assert_eq!(store.templates.len(), 1);
        assert_eq!(store.find("Base").unwrap().spec.processor_count, 2);
        assert_eq!(Store::load(Some(dir.clone())).templates.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn templates_can_be_renamed_and_removed() {
        let dir = scratch("rename");
        let mut store = Store::load(Some(dir.clone()));
        store.save(sample("One", TemplateMode::Config)).unwrap();
        store.save(sample("Two", TemplateMode::Config)).unwrap();
        assert!(store.describe("One", "Two", "").is_err(), "the name is taken");
        store.describe("One", "First", "The first one").unwrap();
        assert!(store.find("One").is_none());
        assert_eq!(store.find("First").unwrap().description, "The first one");
        assert!(!dir.join("One.json").exists() && dir.join("First.json").exists());
        store.remove("Two").unwrap();
        store.remove("Two").unwrap(); // Already gone: not an error.
        assert_eq!(Store::load(Some(dir.clone())).templates.len(), 1);
        assert!(store.save(sample("   ", TemplateMode::Config)).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_broken_file_is_reported_and_skipped() {
        let dir = scratch("broken");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("bad.json"), "{ nope").unwrap();
        std::fs::write(dir.join("notes.txt"), "not a template").unwrap();
        let store = Store::load(Some(dir.clone()));
        assert!(store.templates.is_empty());
        assert_eq!(store.problems.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_machine_gets_the_template_settings_and_its_own_name() {
        let template = sample("Base", TemplateMode::Config);
        let spec = template.spec_for(" Lab / Web ", " Box ");
        assert_eq!(spec.name, "Lab/Web/Box");
        assert_eq!(spec.processor_count, 6);
        assert_eq!(spec.unattend, None);
        assert_eq!(template.summary(), "6 processors · 8 GB memory · 127 GB disk");
        assert_eq!(copy_folder(r"D:\Templates", "Agent: build/01"), r"D:\Templates\Agent_ build_01");
    }

    #[test]
    fn the_settings_of_a_machine_become_a_template() {
        let vm = VmSummary { memory_startup: 4 * GB, ..VmSummary::default() };
        let details = VmDetails {
            generation: 2,
            processor: ProcessorSettings { count: 4, nested_virtualization: true, ..Default::default() },
            memory: MemorySettings { startup: 6 * GB, dynamic: true, ..Default::default() },
            firmware: FirmwareSettings { secure_boot: true, secure_boot_template: "MicrosoftWindows".into(), ..Default::default() },
            security: SecuritySettings { tpm_enabled: true, ..Default::default() },
            disks: vec![DiskDrive {
                vhd: Some(VhdInfo { size: 80 * GB, ..Default::default() }),
                ..Default::default()
            }],
            dvds: vec![
                DvdDrive { path: r"C:\VMs\Box\SuperV-Setup-Windows.iso".into(), ..Default::default() },
                DvdDrive { path: r"C:\ISO\win11.iso".into(), ..Default::default() },
            ],
            nics: vec![Nic { switch_name: "Lab".into(), ..Default::default() }],
            ..Default::default()
        };
        let spec = spec_of(&vm, &details);
        assert_eq!((spec.generation, spec.processor_count, spec.memory_startup), (2, 4, 6 * GB));
        assert!(spec.dynamic_memory && spec.secure_boot && spec.tpm && spec.nested_virtualization);
        assert_eq!(spec.disk, NewDisk::Create { size: 80 * GB });
        assert_eq!(spec.switch_name, "Lab");
        // The setup disc with its password is never carried over.
        assert_eq!(spec.iso_path, r"C:\ISO\win11.iso");
    }
}
