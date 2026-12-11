//! Super-V Manager: a native manager for Hyper-V virtual machines.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[macro_use]
mod i18n;

mod app;
mod backend;
mod console;
mod fetch;
mod folders;
mod icon;
mod media;
mod model;
mod selftest;
mod templates;
mod util;

use backend::Backend;
use eframe::egui;
use std::sync::Arc;

const USAGE: &str = "\
Super-V Manager

Usage: super-v-manager [options]

  --demo               Use a simulated host instead of Hyper-V (changes nothing)
  --light              Start with the light theme
  --language <code>    Show the interface in this language for this run, for
                       example fr or en (otherwise: the one chosen in the
                       application, or the language of Windows)
  --screenshot <dir>   Save a tour of the interface as PNG files, then exit
  --screenshot-from <step>
                       With --screenshot: start the tour at the first view
                       whose name starts with this (for example 17)
  --self-test <file>   Check the Hyper-V backend on this computer and write a
                       report. Existing virtual machines are only read; a
                       scratch one is created in a temporary folder and
                       deleted again. Needs an elevated session.
  --console-test <vm> <file>
                       Connect to the console of a virtual machine (name or
                       id) like the Console tab does and write a report with
                       pictures of its screen next to it. Only watches,
                       unless --console-keys is given.
  --console-keys       With --console-test: also type into the virtual
                       machine, to check the keyboard and measure how fast
                       the screen reacts. For machines made for testing.
  -h, --help           Show this help
";

/// What the command line asked for.
#[derive(Debug, Default)]
struct Cli {
    options: app::Options,
    self_test: Option<std::path::PathBuf>,
    /// (virtual machine, report file)
    console_test: Option<(String, std::path::PathBuf)>,
    console_keys: bool,
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Option<Cli>, String> {
    let mut cli = Cli::default();
    let mut args = args.skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--demo" => cli.options.demo = true,
            "--light" => cli.options.light = true,
            "--language" => {
                let code = args.next().ok_or("--language needs a language code, for example fr")?;
                cli.options.language = Some(code);
            }
            "--screenshot" => {
                let dir = args.next().ok_or("--screenshot needs a directory")?;
                cli.options.screenshots = Some(dir.into());
            }
            "--screenshot-from" => {
                let step = args.next().ok_or("--screenshot-from needs the name of a view")?;
                cli.options.screenshots_from = Some(step);
            }
            "--self-test" => {
                let file = args.next().ok_or("--self-test needs a report file")?;
                cli.self_test = Some(file.into());
            }
            "--console-test" => {
                let vm = args.next().ok_or("--console-test needs a virtual machine and a report file")?;
                let file = args.next().ok_or("--console-test needs a report file")?;
                cli.console_test = Some((vm, file.into()));
            }
            "--console-keys" => cli.console_keys = true,
            "-h" | "--help" | "/?" => return Ok(None),
            other => return Err(format!("unknown option: {other}")),
        }
    }
    if cli.options.screenshots_from.is_some() && cli.options.screenshots.is_none() {
        return Err("--screenshot-from only makes sense with --screenshot".into());
    }
    if cli.console_keys && cli.console_test.is_none() {
        return Err("--console-keys only makes sense with --console-test".into());
    }
    Ok(Some(cli))
}

fn window_icon() -> egui::IconData {
    const SIZE: usize = 64;
    egui::IconData {
        rgba: icon::icon_rgba(SIZE),
        width: SIZE as u32,
        height: SIZE as u32,
    }
}

fn main() {
    let cli = match parse_args(std::env::args()) {
        Ok(Some(cli)) => cli,
        Ok(None) => {
            print!("{USAGE}");
            return;
        }
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            std::process::exit(2);
        }
    };

    if let Some(report) = &cli.self_test {
        let passed = if cli.options.demo {
            selftest::run_self_test(&backend::mock::DemoBackend::new(), report, false)
        } else {
            selftest::run_self_test(&backend::hyperv::HyperVBackend::new(), report, true)
        };
        std::process::exit(if passed { 0 } else { 1 });
    }
    if let Some((vm, report)) = &cli.console_test {
        let passed = if cli.options.demo {
            console::probe::run(&backend::mock::DemoBackend::new(), vm, report, cli.console_keys)
        } else {
            console::probe::run(&backend::hyperv::HyperVBackend::new(), vm, report, cli.console_keys)
        };
        std::process::exit(if passed { 0 } else { 1 });
    }
    let mut options = cli.options;

    // Without Windows PowerShell there is no Hyper-V to talk to: show the
    // interface with simulated data rather than an empty window.
    if !options.demo && !backend::ps_host::available() {
        options.demo = true;
        options.demo_reason = Some(
            "Windows PowerShell was not found on this computer, so this is a demonstration with simulated virtual machines. Run Super-V Manager on Windows with Hyper-V enabled to manage real ones."
                .into(),
        );
    }
    let backend: Arc<dyn Backend> = if options.demo {
        Arc::new(backend::mock::DemoBackend::new())
    } else {
        Arc::new(backend::hyperv::HyperVBackend::new())
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Super-V Manager")
        .with_inner_size([1320.0, 840.0])
        .with_min_inner_size([940.0, 600.0])
        .with_icon(window_icon())
        .with_drag_and_drop(true);
    let touring = options.screenshots.is_some();
    if touring {
        // The screenshot tour needs a stable size and should not get in the
        // way of whoever is using the computer.
        viewport = viewport.with_resizable(false).with_active(false).with_taskbar(false);
    }
    let mut native_options = eframe::NativeOptions {
        viewport,
        centered: !touring,
        ..Default::default()
    };
    // No finished frame waits behind the one on screen. The default lets one
    // queue up, which costs a whole screen refresh of delay whenever the
    // console's picture changes continuously (a video, a dragged window),
    // and the interface draws far too little to need the head start.
    native_options.wgpu_options.surface = eframe::SurfaceConfig::LOW_LATENCY;
    let result = eframe::run_native(
        "Super-V Manager",
        native_options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, backend, options)))),
    );
    if let Err(error) = result {
        eprintln!("Super-V Manager could not start: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> impl Iterator<Item = String> {
        std::iter::once("super-v-manager").chain(list.iter().copied()).map(str::to_owned).collect::<Vec<_>>().into_iter()
    }

    #[test]
    fn parses_options() {
        let cli = parse_args(args(&["--demo", "--screenshot", "out", "--light"])).unwrap().unwrap();
        assert!(cli.options.demo && cli.options.light);
        assert_eq!(cli.options.language, None);
        let french = parse_args(args(&["--language", "fr"])).unwrap().unwrap();
        assert_eq!(french.options.language.as_deref(), Some("fr"));
        assert_eq!(cli.options.screenshots.as_deref(), Some(std::path::Path::new("out")));
        assert!(cli.self_test.is_none() && cli.options.screenshots_from.is_none());
        let cli = parse_args(args(&["--demo", "--screenshot", "out", "--screenshot-from", "17"])).unwrap().unwrap();
        assert_eq!(cli.options.screenshots_from.as_deref(), Some("17"));
        assert!(parse_args(args(&[])).unwrap().is_some_and(|cli| !cli.options.demo));
        let cli = parse_args(args(&["--self-test", "report.txt"])).unwrap().unwrap();
        assert_eq!(cli.self_test.as_deref(), Some(std::path::Path::new("report.txt")));
        let cli = parse_args(args(&["--console-test", "Lab/Web", "out.txt", "--console-keys"])).unwrap().unwrap();
        assert_eq!(cli.console_test, Some(("Lab/Web".to_owned(), "out.txt".into())));
        assert!(cli.console_keys);
    }

    #[test]
    fn rejects_bad_options() {
        assert!(parse_args(args(&["--nope"])).is_err());
        assert!(parse_args(args(&["--screenshot"])).is_err());
        assert!(parse_args(args(&["--language"])).is_err());
        assert!(parse_args(args(&["--screenshot-from"])).is_err());
        assert!(parse_args(args(&["--screenshot-from", "17"])).is_err());
        assert!(parse_args(args(&["--self-test"])).is_err());
        assert!(parse_args(args(&["--console-test", "vm"])).is_err());
        assert!(parse_args(args(&["--console-keys"])).is_err());
        assert!(parse_args(args(&["--help"])).unwrap().is_none());
    }
}
