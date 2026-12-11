//! Persistent PowerShell sessions speaking a small line protocol.
//!
//! Starting PowerShell and loading the Hyper-V module costs over a second,
//! so sessions are kept alive in a pool and reused. See `scripts/host.ps1`
//! for the wire format.

use super::{Error, Progress, ProgressFn, Result};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const HOST_SCRIPT: &str = include_str!("scripts/host.ps1");
const LIBRARY_SCRIPT: &str = include_str!("scripts/svm.ps1");

/// Reads the real host script from stdin, so nothing but this fixed,
/// quote-free string ever appears on a command line.
const BOOTSTRAP: &str = "$l=[Console]::In.ReadLine();Invoke-Expression ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($l)))";

const MARKER: &str = "@@svm ";

/// Why a call failed.
#[derive(Debug)]
enum CallError {
    /// The request never reached PowerShell; safe to retry on a new session.
    NotSent(String),
    /// The session died while the request was running.
    Broken(String),
    /// The function ran and reported an error.
    Script(String),
}

fn powershell_path() -> std::path::PathBuf {
    #[cfg(windows)]
    {
        // Always the real system binary, never whatever is first on PATH:
        // the application usually runs elevated.
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        std::path::Path::new(&root).join("System32\\WindowsPowerShell\\v1.0\\powershell.exe")
    }
    #[cfg(not(windows))]
    {
        // Under WSL the Windows host is reachable through interop.
        let fixed =
            std::path::Path::new("/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe");
        if fixed.exists() {
            fixed.to_path_buf()
        } else {
            "powershell.exe".into()
        }
    }
}

/// `true` when a Windows PowerShell can be started from this process.
pub fn available() -> bool {
    #[cfg(windows)]
    {
        powershell_path().exists()
    }
    #[cfg(not(windows))]
    {
        powershell_path().exists()
            && std::path::Path::new("/proc/sys/fs/binfmt_misc/WSLInterop").exists()
            || std::env::var_os("WSL_INTEROP").is_some() && powershell_path().exists()
    }
}

pub struct PsSession {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl PsSession {
    pub fn spawn() -> Result<Self> {
        let mut command = Command::new(powershell_path());
        command
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                BOOTSTRAP,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        #[cfg(not(windows))]
        {
            // Windows programs dislike \\wsl.localhost working directories.
            if std::path::Path::new("/mnt/c").is_dir() {
                command.current_dir("/mnt/c");
            }
        }
        let mut child = command
            .spawn()
            .map_err(|e| Error::new(format!("Could not start Windows PowerShell: {e}")))?;
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
        let mut session = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        };

        let hello = format!(
            "{}\n{}\n",
            B64.encode(HOST_SCRIPT),
            B64.encode(LIBRARY_SCRIPT)
        );
        session
            .stdin
            .write_all(hello.as_bytes())
            .and_then(|()| session.stdin.flush())
            .map_err(|e| Error::new(format!("Could not initialize PowerShell: {e}")))?;
        match session.read_reply(0, &mut |_| {}) {
            Ok(_) => Ok(session),
            Err(CallError::Script(m) | CallError::Broken(m) | CallError::NotSent(m)) => {
                Err(Error::new(format!("PowerShell failed to start: {m}")))
            }
        }
    }

    fn call(
        &mut self,
        function: &str,
        args: &Value,
        progress: ProgressFn<'_>,
    ) -> std::result::Result<Value, CallError> {
        let id = self.next_id;
        self.next_id += 1;
        let line = format!("{id} {function} {}\n", B64.encode(args.to_string()));
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|()| self.stdin.flush())
            .map_err(|e| CallError::NotSent(e.to_string()))?;
        self.read_reply(id, progress)
    }

    fn read_reply(
        &mut self,
        id: u64,
        progress: ProgressFn<'_>,
    ) -> std::result::Result<Value, CallError> {
        let mut line = String::new();
        loop {
            line.clear();
            let read = self
                .stdout
                .read_line(&mut line)
                .map_err(|e| CallError::Broken(e.to_string()))?;
            if read == 0 {
                return Err(CallError::Broken(
                    "The PowerShell session ended unexpectedly.".into(),
                ));
            }
            let Some((reply_id, kind, payload)) = parse_reply(&line) else {
                continue; // Not protocol output (a stray warning, for example).
            };
            if reply_id != id {
                continue;
            }
            let payload = decode_payload(payload).map_err(CallError::Broken)?;
            match kind {
                "p" => progress(Progress {
                    percent: payload["pct"]
                        .as_i64()
                        .filter(|p| (0..=100).contains(p))
                        .map(|p| p as u8),
                    message: payload["msg"].as_str().unwrap_or_default().to_owned(),
                }),
                "r" => return Ok(payload),
                "e" => {
                    let message = payload["message"]
                        .as_str()
                        .unwrap_or("Unknown PowerShell error")
                        .to_owned();
                    return Err(CallError::Script(message));
                }
                _ => {}
            }
        }
    }
}

impl Drop for PsSession {
    fn drop(&mut self) {
        // Closing stdin ends the host loop; kill covers a stuck command.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn parse_reply(line: &str) -> Option<(u64, &str, &str)> {
    let rest = line.trim_end().strip_prefix(MARKER)?;
    let mut parts = rest.splitn(3, ' ');
    let id = parts.next()?.parse().ok()?;
    let kind = parts.next()?;
    let payload = parts.next().unwrap_or("");
    Some((id, kind, payload))
}

fn decode_payload(payload: &str) -> std::result::Result<Value, String> {
    let bytes = B64
        .decode(payload.trim())
        .map_err(|e| format!("Malformed reply from PowerShell: {e}"))?;
    let mut value: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Malformed reply from PowerShell: {e}"))?;
    strip_nulls(&mut value);
    Ok(value)
}

/// Removes null object members and null array elements, so that absent
/// values fall back to `#[serde(default)]` instead of failing to parse.
pub fn strip_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(strip_nulls);
        }
        Value::Array(items) => {
            items.retain(|v| !v.is_null());
            items.iter_mut().for_each(strip_nulls);
        }
        _ => {}
    }
}

/// A pool of reusable sessions. Calls run concurrently, each on its own
/// session; idle sessions beyond `max_idle` are closed.
///
/// Hyper-V's PowerShell module caches what it reads, per process, and for a
/// few seconds after a change that cache can be wrong: a new checkpoint is
/// missing from the list, a setting reads back empty, and adding a DVD drive
/// where a hard drive was just removed fails on the stale object. A new
/// process always sees the truth. So reads share pooled sessions, a change
/// gets a session of its own ([`PsPool::call_isolated`]), and once a change
/// is done every session started before it is retired.
pub struct PsPool {
    /// Idle sessions with the generation they were started in.
    idle: Mutex<Vec<(u64, PsSession)>>,
    max_idle: usize,
    /// Advanced after every change; sessions from older generations may
    /// hold stale data and are never reused.
    generation: AtomicU64,
}

impl PsPool {
    pub fn new(max_idle: usize) -> Self {
        Self {
            idle: Mutex::new(Vec::new()),
            max_idle,
            generation: AtomicU64::new(0),
        }
    }

    fn idle(&self) -> std::sync::MutexGuard<'_, Vec<(u64, PsSession)>> {
        self.idle.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn take(&self) -> Option<(u64, PsSession)> {
        let current = self.generation.load(Ordering::SeqCst);
        let mut idle = self.idle();
        while let Some((generation, session)) = idle.pop() {
            if generation == current {
                return Some((generation, session));
            }
        }
        None
    }

    fn give_back(&self, generation: u64, session: PsSession) {
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        let mut idle = self.idle();
        if idle.len() < self.max_idle {
            idle.push((generation, session));
        }
    }

    /// Retires every session started so far.
    fn retire_sessions(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let retired = std::mem::take(&mut *self.idle());
        drop(retired);
    }

    /// Runs a function that only reads, on a pooled session.
    pub fn call(&self, function: &str, args: Value, progress: ProgressFn<'_>) -> Result<Value> {
        // A pooled session may have died while idle; in that case the
        // request was never delivered and a fresh session can take it.
        for attempt in 0..2 {
            let (generation, mut session) = match self.take() {
                Some(pooled) if attempt == 0 => pooled,
                _ => {
                    let generation = self.generation.load(Ordering::SeqCst);
                    (generation, PsSession::spawn()?)
                }
            };
            match session.call(function, &args, progress) {
                Ok(value) => {
                    self.give_back(generation, session);
                    return Ok(value);
                }
                Err(CallError::Script(message)) => {
                    self.give_back(generation, session);
                    return Err(Error::new(message));
                }
                Err(CallError::NotSent(_)) if attempt == 0 => continue,
                Err(CallError::NotSent(message) | CallError::Broken(message)) => {
                    return Err(Error::new(message));
                }
            }
        }
        unreachable!("the second attempt always returns")
    }

    /// Runs a function that changes Hyper-V, on a session of its own, then
    /// retires the pooled sessions so that later reads start afresh. This
    /// happens after a failure too: the change may have been made in part.
    pub fn call_isolated(&self, function: &str, args: Value, progress: ProgressFn<'_>) -> Result<Value> {
        let result = PsSession::spawn().and_then(|mut session| {
            session.call(function, &args, progress).map_err(|error| match error {
                CallError::Script(message) | CallError::NotSent(message) | CallError::Broken(message) => Error::new(message),
            })
        });
        self.retire_sessions();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_protocol_lines() {
        assert_eq!(parse_reply("@@svm 12 r e30=\r\n"), Some((12, "r", "e30=")));
        assert_eq!(parse_reply("@@svm 3 p abc"), Some((3, "p", "abc")));
        assert_eq!(parse_reply("WARNING: something"), None);
        assert_eq!(parse_reply("@@svm x r abc"), None);
    }

    #[test]
    fn strips_nulls_recursively() {
        let mut v = json!({"a": null, "b": [1, null, {"c": null, "d": 2}], "e": "x"});
        strip_nulls(&mut v);
        assert_eq!(v, json!({"b": [1, {"d": 2}], "e": "x"}));
    }

    #[test]
    fn decodes_base64_json() {
        let v = decode_payload(&B64.encode(r#"{"message":"h\u00e9llo","x":null}"#)).unwrap();
        assert_eq!(v, json!({"message": "héllo"}));
        assert!(decode_payload("not base64!").is_err());
    }

    /// End-to-end checks against a real Windows PowerShell. They only need
    /// PowerShell itself (not Hyper-V), and are skipped where it is missing.
    mod live {
        use super::*;

        fn pool() -> Option<PsPool> {
            if !available() {
                eprintln!("skipped: Windows PowerShell is not reachable");
                return None;
            }
            Some(PsPool::new(1))
        }

        #[test]
        fn a_change_gets_its_own_session_and_retires_the_others() {
            let Some(pool) = pool() else { return };
            let session = |v: Value| v["session"].as_str().unwrap().to_owned();
            let echo = || json!({"text": "x"});
            let first = session(pool.call("Svm-Echo", echo(), &mut |_| {}).unwrap());
            assert!(!first.is_empty());
            let again = session(pool.call("Svm-Echo", echo(), &mut |_| {}).unwrap());
            assert_eq!(first, again, "reads reuse the pooled session");

            let isolated = session(pool.call_isolated("Svm-Echo", echo(), &mut |_| {}).unwrap());
            assert_ne!(isolated, first, "a change never runs on a pooled session");
            assert_eq!(pool.idle().len(), 0, "sessions from before the change are retired");

            let after = session(pool.call("Svm-Echo", echo(), &mut |_| {}).unwrap());
            assert!(after != first && after != isolated, "reads after a change start afresh");
            assert_eq!(pool.idle().len(), 1);

            // A failed change retires them as well.
            assert!(pool.call_isolated("Svm-Echo", json!({"fail": "boom"}), &mut |_| {}).is_err());
            assert_eq!(pool.idle().len(), 0);
        }

        #[test]
        fn round_trips_unicode_and_types() {
            let Some(pool) = pool() else { return };
            let args = json!({"text": "héllo \"wörld\" 日本 'q' $x `y", "list": ["a"], "number": 12345678901234u64});
            let v = pool.call("Svm-Echo", args, &mut |_| {}).unwrap();
            assert_eq!(v["text"], "héllo \"wörld\" 日本 'q' $x `y");
            assert_eq!(v["list"], json!(["a"]), "single-element arrays stay arrays");
            assert_eq!(v["number"], 12345678901234u64);
            assert!(v.get("nothing").is_none(), "nulls are stripped");
        }

        #[test]
        fn reports_errors_and_keeps_the_session() {
            let Some(pool) = pool() else { return };
            let err = pool
                .call("Svm-Echo", json!({"fail": "boom: it broke"}), &mut |_| {})
                .unwrap_err();
            assert_eq!(err.message, "boom: it broke");
            // Same session is still usable afterwards.
            let v = pool.call("Svm-Echo", json!({"text": "again"}), &mut |_| {}).unwrap();
            assert_eq!(v["text"], "again");
            assert_eq!(pool.idle().len(), 1);
        }

        #[test]
        fn streams_progress() {
            let Some(pool) = pool() else { return };
            let mut seen = Vec::new();
            pool.call("Svm-Echo", json!({"steps": 3}), &mut |p| seen.push(p))
                .unwrap();
            assert!(!seen.is_empty(), "progress records are forwarded");
            assert!(seen.iter().all(|p| p.message.starts_with("Echo")));
            assert_eq!(seen.last().unwrap().percent, Some(100));
        }

        #[test]
        fn rejects_unknown_functions() {
            let Some(pool) = pool() else { return };
            let err = pool
                .call("Remove-Item", json!({}), &mut |_| {})
                .unwrap_err();
            assert!(err.message.contains("Unknown function"), "{}", err.message);
        }

        #[test]
        fn host_info_answers_without_elevation() {
            let Some(pool) = pool() else { return };
            let v = pool.call("Svm-HostInfo", json!({}), &mut |_| {}).unwrap();
            let info: crate::model::HostInfo = serde_json::from_value(v).unwrap();
            assert!(!info.computer_name.is_empty());
            assert!(info.logical_processors > 0);
            assert!(info.memory_capacity > 0);
            assert!(info.accessible || !info.error.is_empty());
        }

        /// Runs `tools/validate-scripts.ps1`: every cmdlet the embedded
        /// scripts call must exist and accept the parameters it is given.
        #[test]
        fn embedded_scripts_only_use_real_cmdlets_and_parameters() {
            if !available() {
                eprintln!("skipped: Windows PowerShell is not reachable");
                return;
            }
            let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tools")
                .join("validate-scripts.ps1");
            if !script.is_file() {
                // A test binary built elsewhere (cross-compiled, then copied).
                eprintln!("skipped: {} is not on this computer", script.display());
                return;
            }
            // Under WSL the path has to be handed over in its Windows form.
            let script = if cfg!(windows) {
                script.to_string_lossy().into_owned()
            } else {
                match std::process::Command::new("wslpath").arg("-w").arg(&script).output() {
                    Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_owned(),
                    _ => {
                        eprintln!("skipped: cannot translate the script path for Windows");
                        return;
                    }
                }
            };
            let mut command = std::process::Command::new(powershell_path());
            command.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", &script]);
            if !cfg!(windows) && std::path::Path::new("/mnt/c").is_dir() {
                command.current_dir("/mnt/c");
            }
            let output = command.output().expect("PowerShell starts");
            let text = String::from_utf8_lossy(&output.stdout);
            if text.contains("PowerShell module is not installed") {
                eprintln!("skipped: the Hyper-V module is not installed on this computer");
                return;
            }
            assert!(
                output.status.success() && text.lines().any(|line| line.trim() == "OK"),
                "script validation failed:\n{text}"
            );
        }
    }
}
