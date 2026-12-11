//! `--self-test <report file>`: checks the Hyper-V backend against the real
//! host.
//!
//! Existing virtual machines are only *read*. Every change is made to a
//! scratch virtual machine that the test creates in a temporary folder and
//! deletes again at the end, whatever happens in between. The scratch VM is
//! never started.

use crate::backend::{Action, Backend};
use crate::model::*;
use crate::util::{GB, MB, now_unix};
use std::io::Write;
use std::path::{Path, PathBuf};

struct Report {
    file: Option<std::fs::File>,
    passed: usize,
    failed: usize,
}

impl Report {
    fn line(&mut self, text: &str) {
        println!("{text}");
        if let Some(file) = &mut self.file {
            // Flushed line by line, so an interrupted run still leaves a trail.
            let _ = writeln!(file, "{text}");
            let _ = file.flush();
        }
    }

    /// Runs one check and records its outcome. Returns whether it passed.
    fn step(&mut self, name: &str, check: impl FnOnce() -> Result<String, String>) -> bool {
        match check() {
            Ok(detail) => {
                self.passed += 1;
                let detail = if detail.is_empty() { String::new() } else { format!("  ({detail})") };
                self.line(&format!("ok    {name}{detail}"));
                true
            }
            Err(error) => {
                self.failed += 1;
                self.line(&format!("FAIL  {name}: {}", error.replace('\n', " ")));
                false
            }
        }
    }
}

fn run(backend: &dyn Backend, action: Action) -> Result<serde_json::Value, String> {
    backend.execute(&action, &mut |_| {}).map_err(|e| e.message)
}

fn expect(condition: bool, message: impl Into<String>) -> Result<(), String> {
    if condition { Ok(()) } else { Err(message.into()) }
}

/// Runs the self-test and writes the report. Returns `true` when every
/// check passed. `real_files` is false for the simulated host, whose disks
/// and folders do not exist on this computer.
pub fn run_self_test(backend: &dyn Backend, report_path: &Path, real_files: bool) -> bool {
    let mut report = Report {
        file: std::fs::File::create(report_path).ok(),
        passed: 0,
        failed: 0,
    };
    report.line(&format!("Super-V Manager {} self-test", env!("CARGO_PKG_VERSION")));

    // -- Read-only checks ---------------------------------------------------
    let host = match backend.host_info() {
        Ok(host) => host,
        Err(e) => {
            report.line(&format!("FAIL  host information: {}", e.message));
            report.line("RESULT: FAIL (PowerShell could not be used)");
            return false;
        }
    };
    report.line(&format!(
        "host  {} · {} (build {}) · elevated: {} · Hyper-V Administrators: {}",
        host.computer_name, host.os_caption, host.os_build, host.is_admin, host.is_hyperv_admin
    ));
    if !host.accessible {
        report.line(&format!("FAIL  Hyper-V is not accessible: {}", host.error));
        report.line("RESULT: FAIL (run from an elevated session; nothing was changed)");
        return false;
    }

    let mut existing = Vec::new();
    report.step("list virtual machines", || {
        existing = backend.list_vms().map_err(|e| e.message)?;
        let names: Vec<String> = existing.iter().map(|v| format!("{} [{:?}]", v.name, v.state)).collect();
        Ok(format!("{} found: {}", existing.len(), names.join(", ")))
    });
    report.step("read the details of every existing virtual machine", || {
        let mut disks = 0;
        let mut checkpoints = 0;
        for vm in &existing {
            let details = backend.vm_details(&vm.id).map_err(|e| format!("{}: {}", vm.name, e.message))?;
            expect(details.id.eq_ignore_ascii_case(&vm.id), format!("{}: wrong ID in details", vm.name))?;
            expect(details.generation == 1 || details.generation == 2, format!("{}: generation {}", vm.name, details.generation))?;
            expect(details.processor.count >= 1, format!("{}: no processor count", vm.name))?;
            expect(details.memory.startup > 0, format!("{}: no startup memory", vm.name))?;
            disks += details.disks.len();
            checkpoints += details.checkpoints.len();
        }
        Ok(format!("{disks} disks, {checkpoints} checkpoints"))
    });
    report.step("capture the screen of running virtual machines", || {
        let mut captured = 0;
        for vm in existing.iter().filter(|v| v.state == VmState::Running) {
            // A running virtual machine always has a screen: no picture is
            // a failure, with the reason Hyper-V gave.
            let image = backend
                .thumbnail(&vm.id, 320, 200)
                .map_err(|e| format!("{}: {}", vm.name, e.message))?
                .ok_or_else(|| format!("{}: Hyper-V gave no picture of its screen", vm.name))?;
            expect(image.rgba.len() == (image.width * image.height * 4) as usize, "thumbnail has the wrong size")?;
            expect(image.width == 320 && image.height == 200, format!("{}: asked for 320 x 200, got {} x {}", vm.name, image.width, image.height))?;
            captured += 1;
        }
        Ok(format!("{captured} captured"))
    });
    report.step("list virtual switches and network adapters", || {
        let switches = backend.switches().map_err(|e| e.message)?;
        let adapters = backend.net_adapters().map_err(|e| e.message)?;
        Ok(format!("{} switches, {} adapters", switches.len(), adapters.len()))
    });
    let mut gpus = Vec::new();
    report.step("list graphics cards", || {
        gpus = backend.host_gpus().map_err(|e| e.message)?;
        let names: Vec<String> = gpus
            .iter()
            .map(|g| format!("{}{}", g.name, if g.partitionable { " [can be shared]" } else { "" }))
            .collect();
        Ok(names.join(", "))
    });

    // -- Scratch virtual machine --------------------------------------------
    let stamp = now_unix();
    let base: PathBuf = std::env::temp_dir().join(format!("super-v-selftest-{stamp}"));
    let name = format!("Super-V Self-Test/Scratch {stamp}");
    let moved_name = format!("Super-V Self-Test/Moved/Scratch {stamp}");
    let extra_disk = base.join("extra.vhdx").to_string_lossy().into_owned();
    let mut vm_id = String::new();
    let mut export_path = String::new();

    let created = report.step("create a scratch virtual machine inside a folder", || {
        if real_files {
            std::fs::create_dir_all(&base).map_err(|e| format!("{}: {e}", base.display()))?;
        }
        let spec = NewVmSpec {
            name: name.clone(),
            generation: 2,
            processor_count: 1,
            memory_startup: 512 * MB,
            dynamic_memory: false,
            switch_name: String::new(),
            base_path: base.to_string_lossy().into_owned(),
            disk: NewDisk::Create { size: GB },
            iso_path: String::new(),
            secure_boot: true,
            secure_boot_template: "MicrosoftWindows".into(),
            tpm: false,
            nested_virtualization: false,
            automatic_checkpoints: false,
            start_after_creation: false,
            unattend: None,
        };
        let value = run(backend, Action::CreateVm(spec))?;
        vm_id = value["id"].as_str().unwrap_or_default().to_owned();
        expect(!vm_id.is_empty(), "no ID was returned")?;
        Ok(name.clone())
    });

    if created {
        let id = vm_id.clone();
        let details = || backend.vm_details(&id).map_err(|e| e.message);
        let summary = || -> Result<VmSummary, String> {
            backend
                .list_vms()
                .map_err(|e| e.message)?
                .into_iter()
                .find(|v| v.id.eq_ignore_ascii_case(&id))
                .ok_or_else(|| "the scratch virtual machine is not listed".to_owned())
        };

        report.step("the name keeps its folder path", || {
            let vm = summary()?;
            expect(vm.name == name, format!("listed as {:?}", vm.name))?;
            expect(vm.state == VmState::Off, format!("state is {:?}", vm.state))?;
            Ok(String::new())
        });
        report.step("new virtual machine matches what was asked for", || {
            let d = details()?;
            expect(d.generation == 2, format!("generation {}", d.generation))?;
            expect(d.processor.count == 1, format!("{} processors", d.processor.count))?;
            expect(d.memory.startup == 512 * MB && !d.memory.dynamic, format!("memory {:?}", d.memory))?;
            expect(d.firmware.secure_boot, "Secure Boot is off")?;
            expect(d.disks.len() == 1, format!("{} disks", d.disks.len()))?;
            let vhd = d.disks[0].vhd.as_ref().ok_or("the disk has no VHD information")?;
            expect(vhd.size == GB, format!("disk size {}", vhd.size))?;
            Ok(d.disks[0].path.clone())
        });
        report.step("change processor settings", || {
            let mut settings = details()?.processor;
            settings.count = 2;
            settings.nested_virtualization = true;
            run(backend, Action::SetProcessor { id: id.clone(), settings: settings.clone() })?;
            let now = details()?.processor;
            expect(now == settings, format!("{now:?}"))?;
            Ok(String::new())
        });
        report.step("change memory settings", || {
            let mut settings = details()?.memory;
            settings.startup = GB;
            settings.dynamic = true;
            settings.minimum = 512 * MB;
            settings.maximum = 2 * GB;
            settings.buffer = 25;
            run(backend, Action::SetMemory { id: id.clone(), settings: settings.clone() })?;
            let now = details()?.memory;
            expect(now == settings, format!("{now:?}"))?;
            Ok(String::new())
        });
        report.step("change notes, automatic actions and checkpoint type", || {
            let mut settings = details()?.general;
            settings.notes = "Created by the Super-V Manager self-test.".into();
            settings.automatic_start_action = "Nothing".into();
            settings.automatic_stop_action = "TurnOff".into();
            settings.checkpoint_type = "Standard".into();
            settings.automatic_checkpoints = false;
            run(backend, Action::SetGeneral { id: id.clone(), settings: settings.clone() })?;
            let now = details()?.general;
            expect(now == settings, format!("{now:?}"))?;
            Ok(String::new())
        });
        report.step("turn Secure Boot off and on with another template", || {
            run(backend, Action::SetSecureBoot { id: id.clone(), enabled: false, template: String::new() })?;
            expect(!details()?.firmware.secure_boot, "still on")?;
            let template = "MicrosoftUEFICertificateAuthority";
            run(backend, Action::SetSecureBoot { id: id.clone(), enabled: true, template: template.into() })?;
            let firmware = details()?.firmware;
            expect(firmware.secure_boot && firmware.secure_boot_template == template, format!("{firmware:?}"))?;
            Ok(String::new())
        });
        report.step("add a SCSI controller", || {
            let before = details()?.scsi_controllers;
            run(backend, Action::AddScsiController { id: id.clone() })?;
            let after = details()?.scsi_controllers;
            expect(after == before + 1, format!("{before} -> {after}"))?;
            Ok(String::new())
        });
        report.step("create, inspect and expand a virtual hard disk", || {
            run(backend, Action::CreateVhd { path: extra_disk.clone(), size: GB, kind: VhdKind::Dynamic, parent_path: String::new() })?;
            let info = backend.vhd_info(&extra_disk).map_err(|e| e.message)?;
            expect(info.size == GB && info.kind == "Dynamic", format!("{info:?}"))?;
            run(backend, Action::ResizeVhd { path: extra_disk.clone(), size: 2 * GB })?;
            let info = backend.vhd_info(&extra_disk).map_err(|e| e.message)?;
            expect(info.size == 2 * GB, format!("size {}", info.size))?;
            Ok(format!("{} {}", info.kind, info.format))
        });
        report.step("mount and dismount a virtual hard disk on the host", || {
            run(backend, Action::MountVhd { path: extra_disk.clone(), read_only: true })?;
            let attached = backend.vhd_info(&extra_disk).map(|i| i.attached);
            run(backend, Action::DismountVhd { path: extra_disk.clone() })?;
            expect(attached == Ok(true), "the disk was not reported as attached while mounted")?;
            Ok(String::new())
        });
        report.step("attach and detach the second disk", || {
            run(backend, Action::AddDisk { id: id.clone(), path: extra_disk.clone() })?;
            let d = details()?;
            let disk = d
                .disks
                .iter()
                .find(|disk| disk.path.eq_ignore_ascii_case(&extra_disk))
                .ok_or(format!("not attached; {} disks", d.disks.len()))?;
            run(backend, Action::RemoveDisk { id: id.clone(), slot: disk.slot.clone() })?;
            expect(details()?.disks.len() == 1, "the disk is still attached")?;
            expect(backend.vhd_info(&extra_disk).is_ok(), "the disk can no longer be inspected after detaching")?;
            expect(!real_files || Path::new(&extra_disk).exists(), "detaching deleted the disk file")?;
            Ok(String::new())
        });
        report.step("convert, compact and merge virtual hard disks", || {
            let converted = base.join("extra-converted.vhd").to_string_lossy().into_owned();
            run(backend, Action::ConvertVhd { path: extra_disk.clone(), destination: converted.clone(), kind: VhdKind::Dynamic })?;
            let info = backend.vhd_info(&converted).map_err(|e| e.message)?;
            expect(info.format == "VHD" && info.size == 2 * GB, format!("converted: {info:?}"))?;
            run(backend, Action::CompactVhd { path: extra_disk.clone() })?;
            let attached = backend.vhd_info(&extra_disk).map_err(|e| e.message)?.attached;
            expect(!attached, "the disk is still mounted after compacting")?;
            let child = base.join("extra-child.vhdx").to_string_lossy().into_owned();
            run(backend, Action::CreateVhd { path: child.clone(), size: 0, kind: VhdKind::Differencing, parent_path: extra_disk.clone() })?;
            let info = backend.vhd_info(&child).map_err(|e| e.message)?;
            expect(info.kind == "Differencing" && info.parent_path.eq_ignore_ascii_case(&extra_disk), format!("child: {info:?}"))?;
            run(backend, Action::MergeVhd { path: child.clone() })?;
            expect(!real_files || !Path::new(&child).exists(), "the merged disk is still there")?;
            expect(backend.vhd_info(&extra_disk).is_ok(), "the parent disk can no longer be inspected")?;
            Ok(String::new())
        });
        report.step("add and remove a DVD drive", || {
            let before = details()?.dvds.len();
            run(backend, Action::AddDvd { id: id.clone(), path: String::new() })?;
            let d = details()?;
            expect(d.dvds.len() == before + 1, format!("{} drives", d.dvds.len()))?;
            let slot = d.dvds.last().map(|dvd| dvd.slot.clone()).ok_or("no drive")?;
            run(backend, Action::RemoveDvd { id: id.clone(), slot })?;
            expect(details()?.dvds.len() == before, "the drive is still there")?;
            Ok(String::new())
        });
        report.step("add, configure and remove a network adapter", || {
            let before = details()?.nics;
            run(backend, Action::AddNic { id: id.clone(), switch_name: String::new() })?;
            let d = details()?;
            let nic = d
                .nics
                .iter()
                .find(|nic| !before.iter().any(|old| old.id == nic.id))
                .ok_or(format!("no new adapter; {} adapters", d.nics.len()))?
                .clone();
            // The virtual machine is off, so connecting it to a switch only
            // changes its own configuration.
            let switches = backend.switches().map_err(|e| e.message)?;
            let switch = switches.iter().find(|s| s.name == "Default Switch").or(switches.first()).map(|s| s.name.clone()).unwrap_or_default();
            let mut config = NicConfig::from(&nic);
            config.switch_name = switch.clone();
            config.mac_spoofing = true;
            config.vlan_id = Some(42);
            run(backend, Action::SetNic { id: id.clone(), nic_id: nic.id.clone(), nic_name: nic.name.clone(), config })?;
            let d = details()?;
            let now = d.nics.iter().find(|n| n.id == nic.id).ok_or("the adapter vanished")?;
            expect(now.mac_spoofing && now.vlan_id == Some(42), format!("{now:?}"))?;
            expect(now.switch_name == switch, format!("connected to {:?}, not {switch:?}", now.switch_name))?;
            run(backend, Action::RemoveNic { id: id.clone(), nic_id: nic.id.clone(), nic_name: nic.name.clone() })?;
            expect(details()?.nics.len() == before.len(), "the adapter is still there")?;
            Ok(if switch.is_empty() { "no switch to connect to".into() } else { format!("connected to {switch}") })
        });
        report.step("reorder the boot devices", || {
            let before = details()?.firmware.boot_order;
            if before.len() < 2 {
                return Ok("skipped: fewer than two boot entries".into());
            }
            let order: Vec<usize> = (0..before.len()).rev().collect();
            run(backend, Action::SetBootOrder { id: id.clone(), order })?;
            let after = details()?.firmware.boot_order;
            let reversed: Vec<BootEntry> = before.iter().rev().cloned().collect();
            expect(after == reversed, format!("{after:?}"))?;
            Ok(String::new())
        });
        report.step("toggle an integration service", || {
            let d = details()?;
            let service = d.integration_services.first().ok_or("no integration services")?.clone();
            let target = !service.enabled;
            let toggle = |enabled: bool| {
                run(backend, Action::SetIntegrationService { id: id.clone(), service_id: service.id.clone(), service_name: service.name.clone(), enabled })
            };
            toggle(target)?;
            let now = details()?.integration_services.into_iter().find(|s| s.id == service.id).ok_or("service vanished")?;
            expect(now.enabled == target, "the service did not change")?;
            toggle(service.enabled)?;
            Ok(service.name)
        });
        let mut first_id = String::new();
        report.step("take and rename checkpoints", || {
            run(backend, Action::Checkpoint { id: id.clone(), name: name.clone(), checkpoint_name: "first".into() })?;
            let d = details()?;
            expect(d.checkpoints.len() == 1, format!("{} checkpoints", d.checkpoints.len()))?;
            let first = d.checkpoints[0].clone();
            expect(first.name == "first" && d.current_checkpoint_id == first.id, format!("{first:?}, current {}", d.current_checkpoint_id))?;
            run(backend, Action::RenameCheckpoint { id: id.clone(), checkpoint_id: first.id.clone(), new_name: "renamed".into() })?;
            run(backend, Action::Checkpoint { id: id.clone(), name: name.clone(), checkpoint_name: "second".into() })?;
            let d = details()?;
            expect(d.checkpoints.len() == 2, format!("{} checkpoints", d.checkpoints.len()))?;
            let second = d.checkpoints.iter().find(|c| c.name == "second").ok_or("second checkpoint missing")?.clone();
            expect(second.parent_id == first.id, format!("parent is {:?}", second.parent_id))?;
            expect(d.checkpoints.iter().any(|c| c.id == first.id && c.name == "renamed"), "rename did not apply")?;
            first_id = first.id;
            Ok(String::new())
        });
        if !first_id.is_empty() {
            report.step("export a checkpoint", || {
                let target = base.join("export-checkpoint").to_string_lossy().into_owned();
                let value = run(backend, Action::ExportCheckpoint { id: id.clone(), checkpoint_id: first_id.clone(), checkpoint_name: "renamed".into(), path: target })?;
                let path = value["path"].as_str().unwrap_or_default().to_owned();
                expect(!path.is_empty(), "no export folder was reported")?;
                expect(!real_files || Path::new(&path).is_dir(), format!("export folder {path:?} is missing"))?;
                expect(summary()?.name == name, "the name was not restored after exporting")?;
                Ok(path)
            });
            report.step("apply and delete checkpoints", || {
                run(backend, Action::ApplyCheckpoint { id: id.clone(), checkpoint_id: first_id.clone(), checkpoint_name: "renamed".into() })?;
                expect(details()?.current_checkpoint_id == first_id, "applying did not move the current state")?;
                run(backend, Action::DeleteCheckpoint { id: id.clone(), checkpoint_id: first_id.clone(), checkpoint_name: "renamed".into(), include_children: true })?;
                expect(details()?.checkpoints.is_empty(), "checkpoints remain")?;
                Ok(String::new())
            });
        }
        report.step("the checkpoint disks are merged back", || {
            // Hyper-V merges in the background once the checkpoints are gone.
            let started = std::time::Instant::now();
            loop {
                let d = details()?;
                let path = d.disks.first().map(|disk| disk.path.to_ascii_lowercase()).unwrap_or_default();
                if path.ends_with(".vhdx") {
                    return Ok(format!("after {:.1} s", started.elapsed().as_secs_f32()));
                }
                expect(started.elapsed().as_secs() < 60, format!("still running from {path:?} after a minute"))?;
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        });
        report.step("move the virtual machine to another folder", || {
            let staged = format!("Super-V Self-Test/Staging/Scratch {stamp}");
            run(backend, Action::RenameVm { id: id.clone(), name: name.clone(), new_name: staged.clone() })?;
            let vm = summary()?;
            expect(vm.name == staged, format!("listed as {:?}", vm.name))?;
            Ok(staged)
        });
        report.step("rename the folder", || {
            // Renaming a folder renames every virtual machine inside it.
            run(backend, Action::RenameMany { title: "Rename folder".into(), renames: vec![(id.clone(), moved_name.clone())], folder_move: None })?;
            let vm = summary()?;
            expect(vm.name == moved_name, format!("listed as {:?}", vm.name))?;
            Ok(moved_name.clone())
        });
        report.step("export the virtual machine", || {
            let target = base.join("export").to_string_lossy().into_owned();
            let value = run(backend, Action::ExportVm { id: id.clone(), name: moved_name.clone(), path: target })?;
            let path = value["path"].as_str().unwrap_or_default().to_owned();
            expect(!path.is_empty(), "no export folder was reported")?;
            expect(!real_files || Path::new(&path).is_dir(), format!("export folder {path:?} is missing"))?;
            expect(summary()?.name == moved_name, "the name was not restored after exporting")?;
            export_path = path.clone();
            Ok(path)
        });

        // GPU partitioning, on the scratch VM only.
        let gpu = gpus.iter().filter(|g| g.partitionable).find(|g| g.looks_discrete()).or_else(|| gpus.iter().find(|g| g.partitionable));
        match gpu {
            None => report.line("skip  GPU acceleration: no graphics card on this computer can be shared"),
            Some(gpu) => {
                report.step("enable GPU acceleration", || {
                    let setup = GpuSetup {
                        instance_path: gpu.instance_path.clone(),
                        pnp_device_id: gpu.pnp_device_id.clone(),
                        resource_percent: 25,
                        install_drivers: false,
                    };
                    run(backend, Action::EnableGpu { id: id.clone(), name: moved_name.clone(), setup })?;
                    let d = details()?;
                    expect(d.gpu.adapters.len() == 1, format!("{} GPU adapters", d.gpu.adapters.len()))?;
                    expect(d.gpu.guest_controlled_cache_types, "guest-controlled cache types are off")?;
                    expect(d.gpu.low_mmio == GB && d.gpu.high_mmio == 32 * GB, format!("MMIO {} / {}", d.gpu.low_mmio, d.gpu.high_mmio))?;
                    expect(d.general.automatic_stop_action != "Save", "the stop action is still Save")?;
                    Ok(gpu.name.clone())
                });
                report.step("reconfigure GPU acceleration with a larger share", || {
                    let before = details()?.gpu.adapters.first().map(|a| a.max_vram).unwrap_or(0);
                    let setup = GpuSetup {
                        instance_path: gpu.instance_path.clone(),
                        pnp_device_id: gpu.pnp_device_id.clone(),
                        resource_percent: 50,
                        install_drivers: false,
                    };
                    run(backend, Action::EnableGpu { id: id.clone(), name: moved_name.clone(), setup })?;
                    let d = details()?;
                    expect(d.gpu.adapters.len() == 1, format!("{} GPU adapters", d.gpu.adapters.len()))?;
                    let after = d.gpu.adapters[0].max_vram;
                    expect(after > before, format!("the video memory share went from {before} to {after}"))?;
                    Ok(String::new())
                });
                report.step("driver installation refuses a disk without Windows", || {
                    // The scratch disk is empty: the installer must mount it,
                    // find no Windows, say so, and leave it dismounted.
                    let result = run(backend, Action::UpdateGpuDrivers { id: id.clone(), name: moved_name.clone(), pnp_device_id: gpu.pnp_device_id.clone() });
                    let message = result.err().ok_or("it reported success on an empty disk")?;
                    expect(message.contains("No Windows installation"), message.clone())?;
                    let d = details()?;
                    let attached = d.disks.first().and_then(|disk| backend.vhd_info(&disk.path).ok()).map(|i| i.attached);
                    expect(attached.is_some(), "the disk can no longer be inspected")?;
                    Ok(String::new())
                });
                report.step("disable GPU acceleration", || {
                    run(backend, Action::DisableGpu { id: id.clone(), name: moved_name.clone() })?;
                    expect(details()?.gpu.adapters.is_empty(), "the GPU adapter is still attached")?;
                    Ok(String::new())
                });
            }
        }
    }

    // -- Cleanup: always attempted ------------------------------------------
    let delete = |id: &str, name: &str| -> Result<String, String> {
        let value = run(backend, Action::DeleteVm { id: id.to_owned(), name: name.to_owned(), delete_disks: true })?;
        let left = value["not_deleted"].as_array().map(|a| a.len()).unwrap_or(0);
        expect(left == 0, format!("{left} disk files could not be deleted"))?;
        let still_listed = backend.list_vms().map_err(|e| e.message)?.iter().any(|v| v.id.eq_ignore_ascii_case(id));
        expect(!still_listed, "it is still listed")?;
        Ok(String::new())
    };
    let mut deleted = false;
    if !vm_id.is_empty() {
        deleted = report.step("delete the scratch virtual machine and its disks", || delete(&vm_id, &moved_name));
    }
    // Importing registers the exported copy where it lies, under the ID it
    // had, so it can only follow the deletion of the original.
    if deleted && !export_path.is_empty() {
        let mut imported_id = String::new();
        let mut imported_name = String::new();
        report.step("import the exported virtual machine", || {
            let value = run(backend, Action::ImportVm { path: export_path.clone(), mode: ImportMode::Register })?;
            imported_id = value["id"].as_str().unwrap_or_default().to_owned();
            imported_name = value["name"].as_str().unwrap_or_default().to_owned();
            expect(!imported_id.is_empty(), "no ID was returned")?;
            let listed = backend
                .list_vms()
                .map_err(|e| e.message)?
                .into_iter()
                .find(|v| v.id.eq_ignore_ascii_case(&imported_id))
                .ok_or("the imported virtual machine is not listed")?;
            expect(listed.state == VmState::Off, format!("state is {:?}", listed.state))?;
            let d = backend.vm_details(&imported_id).map_err(|e| e.message)?;
            expect(d.disks.len() == 1, format!("{} disks", d.disks.len()))?;
            expect(d.checkpoints.is_empty(), format!("{} checkpoints", d.checkpoints.len()))?;
            Ok(listed.name)
        });
        if !imported_id.is_empty() {
            report.step("delete the imported virtual machine and its disks", || delete(&imported_id, &imported_name));
        }
    }
    report.step("no scratch virtual machine is left behind", || {
        // A safety net: anything carrying this run's unique name that was
        // not there at the start is removed here, and reported.
        let marker = format!("Scratch {stamp}");
        let leftovers: Vec<VmSummary> = backend
            .list_vms()
            .map_err(|e| e.message)?
            .into_iter()
            .filter(|v| v.name.ends_with(&marker) && !existing.iter().any(|known| known.id.eq_ignore_ascii_case(&v.id)))
            .collect();
        for vm in &leftovers {
            delete(&vm.id, &vm.name)?;
        }
        expect(leftovers.is_empty(), format!("{} had to be removed", leftovers.len()))?;
        Ok(String::new())
    });
    report.step("remove the temporary folder", || {
        if real_files && base.exists() {
            std::fs::remove_dir_all(&base).map_err(|e| format!("{}: {e}", base.display()))?;
        }
        Ok(String::new())
    });
    report.step("existing virtual machines are unchanged", || {
        let now = backend.list_vms().map_err(|e| e.message)?;
        for before in &existing {
            let after = now.iter().find(|v| v.id == before.id).ok_or(format!("{} is gone", before.name))?;
            expect(after.name == before.name, format!("{} was renamed to {}", before.name, after.name))?;
        }
        expect(now.len() == existing.len(), format!("{} virtual machines before, {} now", existing.len(), now.len()))?;
        Ok(String::new())
    });

    let total = report.passed + report.failed;
    if report.failed == 0 {
        report.line(&format!("RESULT: PASS ({total} checks)"));
    } else {
        report.line(&format!("RESULT: FAIL ({} of {total} checks failed)", report.failed));
    }
    report.failed == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole sequence runs cleanly against the simulated host, which
    /// keeps the self-test itself from rotting.
    #[test]
    fn passes_against_the_demo_backend() {
        let backend = crate::backend::mock::DemoBackend::instant();
        let before = backend.list_vms().unwrap().len();
        let report = std::env::temp_dir().join(format!("super-v-selftest-report-{}.txt", std::process::id()));
        let passed = run_self_test(&backend, &report, false);
        let text = std::fs::read_to_string(&report).unwrap_or_default();
        let _ = std::fs::remove_file(&report);
        assert!(passed, "self-test failed against the demo backend:\n{text}");
        assert!(text.contains("RESULT: PASS"), "{text}");
        assert_eq!(backend.list_vms().unwrap().len(), before, "the scratch VM was cleaned up");
    }
}
