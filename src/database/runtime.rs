//! Subprocess adapter for database lifecycle operations.
//!
//! All external commands (the configured OCI runtime CLI, `systemctl --user`,
//! backup hooks) are invoked with explicit argument arrays (CONST-10), never
//! `sh -c`. Tests use [`MockDatabaseRuntime`] to avoid requiring a container
//! runtime or systemd.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use uuid::Uuid;

use crate::core::errors::{HostctlError, Result};
use crate::runtime::{run_systemctl_user, Runtime};

/// Output of a one-shot configured-runtime `exec` invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecOutput {
    pub success: bool,
    pub status_code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl ExecOutput {
    pub fn ok(stdout: impl Into<String>) -> Self {
        Self {
            success: true,
            status_code: 0,
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    pub fn failed(status_code: i32, stderr: impl Into<String>) -> Self {
        Self {
            success: false,
            status_code,
            stdout: String::new(),
            stderr: stderr.into(),
        }
    }

    pub fn require_success(&self, context: &str) -> Result<()> {
        if self.success {
            Ok(())
        } else {
            Err(HostctlError::io_error(format!(
                "{} failed (exit code {}): {}",
                context,
                self.status_code,
                self.stderr.trim()
            )))
        }
    }
}

/// Side-effecting operations needed by `hostctl db *` commands.
pub trait DatabaseRuntime: Send + Sync {
    /// Pull an engine/application image via the configured OCI runtime.
    fn pull_image(&self, image: &str) -> Result<()>;

    /// Reload the user systemd manager after writing unit files.
    fn daemon_reload(&self) -> Result<()>;

    /// Start a user unit (`systemctl --user start <unit>`).
    fn start_unit(&self, unit: &str) -> Result<()>;

    /// Enable and start a user unit (`systemctl --user enable --now <unit>`).
    fn enable_unit(&self, unit: &str) -> Result<()>;

    /// Run `<runtime> exec <container> <args...>` and capture stdout/stderr.
    fn exec_capture(&self, container: &str, args: &[String]) -> Result<ExecOutput>;

    /// Stream `<runtime> exec <container> <args...>` stdout through gzip into
    /// `output` (written atomically with mode 0600).
    fn dump_gzip(&self, container: &str, args: &[String], output: &Path) -> Result<()>;

    /// Stream a gzip-compressed SQL file into `<runtime> exec -i <container> <args...>` stdin.
    fn restore_gzip(&self, container: &str, args: &[String], input: &Path) -> Result<()>;

    /// Invoke a configured external backup hook with `BACKUP_FILE=<backup>`.
    fn run_external_hook(&self, hook: &Path, backup_file: &Path) -> Result<()>;
}

/// Real implementation backed by the configured OCI runtime and
/// `systemctl --user`.
#[derive(Debug, Clone)]
pub struct RealDatabaseRuntime {
    runtime: Runtime,
}

impl RealDatabaseRuntime {
    /// Build a runtime adapter for the configured OCI backend.
    pub fn new(runtime: Runtime) -> Self {
        Self { runtime }
    }

    /// Default Podman-backed adapter (for tests and backwards compatibility).
    pub fn podman() -> Self {
        Self::new(Runtime::podman())
    }

    /// The configured OCI runtime descriptor.
    pub fn runtime(&self) -> &Runtime {
        &self.runtime
    }
}

impl Default for RealDatabaseRuntime {
    fn default() -> Self {
        Self::podman()
    }
}

fn runtime_command(runtime: &Runtime) -> Command {
    let mut cmd = Command::new(runtime.binary());
    for (key, value) in crate::runtime::runtime_env_vars(runtime) {
        cmd.env(key, value);
    }
    cmd
}

impl DatabaseRuntime for RealDatabaseRuntime {
    fn pull_image(&self, image: &str) -> Result<()> {
        let mut cmd = runtime_command(&self.runtime);
        let status = cmd.args(["pull", image]).status().map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to run {} pull: {}",
                self.runtime.binary(),
                e
            ))
        })?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "{} pull failed (exit {})",
                self.runtime.binary(),
                status
            )));
        }
        Ok(())
    }

    fn daemon_reload(&self) -> Result<()> {
        run_systemctl_user(&["daemon-reload"])
    }

    fn start_unit(&self, unit: &str) -> Result<()> {
        run_systemctl_user(&["start", unit])
    }

    fn enable_unit(&self, unit: &str) -> Result<()> {
        run_systemctl_user(&["enable", "--now", unit])
    }

    fn exec_capture(&self, container: &str, args: &[String]) -> Result<ExecOutput> {
        let output = runtime_command(&self.runtime)
            .arg("exec")
            .arg(container)
            .args(args)
            .output()
            .map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to run {} exec {}: {}",
                    self.runtime.binary(),
                    container,
                    e
                ))
            })?;
        Ok(ExecOutput {
            success: output.status.success(),
            status_code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    fn dump_gzip(&self, container: &str, args: &[String], output: &Path) -> Result<()> {
        let parent = output.parent().ok_or_else(|| {
            HostctlError::io_error(format!(
                "Backup output path has no parent directory: {}",
                output.display()
            ))
        })?;
        fs::create_dir_all(parent).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to create backup directory {}: {}",
                parent.display(),
                e
            ))
        })?;

        let temp_path = parent.join(format!(
            ".tmp.{}.{}",
            Uuid::new_v4(),
            output
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "backup.sql.gz".to_string())
        ));

        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(crate::core::fs::SECRET_FILE_MODE);
        }
        let file = opts.open(&temp_path).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to create temporary backup {}: {}",
                temp_path.display(),
                e
            ))
        })?;

        let mut child = match runtime_command(&self.runtime)
            .arg("exec")
            .arg(container)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(e) => {
                let _ = fs::remove_file(&temp_path);
                return Err(HostctlError::io_error(format!(
                    "Failed to start {} exec {}: {}",
                    self.runtime.binary(),
                    container,
                    e
                )));
            }
        };

        let mut stderr_pipe = child.stderr.take().expect("stderr piped");
        let stderr_handle = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr_pipe.read_to_end(&mut buf);
            buf
        });

        let stdout = child.stdout.take().expect("stdout piped");
        let mut encoder = GzEncoder::new(file, Compression::default());
        let copy_result = {
            let mut reader = stdout;
            io::copy(&mut reader, &mut encoder)
                .map_err(|e| HostctlError::io_error(format!("Failed to stream backup: {}", e)))
        };

        let finish_result = match copy_result {
            Ok(_) => encoder
                .finish()
                .and_then(|file| {
                    file.sync_all()?;
                    Ok(())
                })
                .map_err(|e| HostctlError::io_error(format!("Failed to finalize backup: {}", e))),
            Err(e) => Err(e),
        };

        let status = child.wait().map_err(|e| {
            HostctlError::io_error(format!(
                "Failed waiting for {} exec: {}",
                self.runtime.binary(),
                e
            ))
        })?;
        let stderr = stderr_handle.join().unwrap_or_default();

        if let Err(e) = finish_result {
            let _ = fs::remove_file(&temp_path);
            return Err(e);
        }

        if !status.success() {
            let _ = fs::remove_file(&temp_path);
            return Err(HostctlError::io_error(format!(
                "Database dump failed (exit {}): {}",
                status,
                String::from_utf8_lossy(&stderr).trim()
            )));
        }

        // Atomic rename preserves the 0600 mode of the temp file.
        crate::core::fs::rename_replace(&temp_path, output).inspect_err(|_| {
            let _ = fs::remove_file(&temp_path);
        })?;
        Ok(())
    }

    fn restore_gzip(&self, container: &str, args: &[String], input: &Path) -> Result<()> {
        let file = File::open(input).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to open backup file {}: {}",
                input.display(),
                e
            ))
        })?;
        let mut decoder = GzDecoder::new(std::io::BufReader::new(file));

        let mut child = runtime_command(&self.runtime)
            .arg("exec")
            .arg("-i")
            .arg(container)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to start {} exec -i {}: {}",
                    self.runtime.binary(),
                    container,
                    e
                ))
            })?;

        let mut stderr_pipe = child.stderr.take().expect("stderr piped");
        let stderr_handle = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr_pipe.read_to_end(&mut buf);
            buf
        });

        let mut stdin = child.stdin.take().expect("stdin piped");
        let copy_result = io::copy(&mut decoder, &mut stdin)
            .map_err(|e| HostctlError::io_error(format!("Failed to stream restore: {}", e)));
        drop(stdin);

        if let Err(e) = copy_result {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_handle.join();
            return Err(e);
        }

        let status = child
            .wait()
            .map_err(|e| HostctlError::io_error(format!("Failed waiting for restore: {}", e)))?;
        let stderr = stderr_handle.join().unwrap_or_default();
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "Database restore failed (exit {}): {}",
                status,
                String::from_utf8_lossy(&stderr).trim()
            )));
        }
        Ok(())
    }

    fn run_external_hook(&self, hook: &Path, backup_file: &Path) -> Result<()> {
        let status = Command::new(hook)
            .env("BACKUP_FILE", backup_file)
            .status()
            .map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to invoke backup externalHook '{}': {}",
                    hook.display(),
                    e
                ))
            })?;
        if !status.success() {
            return Err(HostctlError::io_error(format!(
                "Backup externalHook '{}' failed (exit {})",
                hook.display(),
                status
            )));
        }
        Ok(())
    }
}

/// Deterministic in-memory runtime for cross-platform unit tests.
#[derive(Debug, Default)]
pub struct MockDatabaseRuntime {
    pub pull_calls: Mutex<Vec<String>>,
    pub daemon_reload_calls: Mutex<usize>,
    pub start_calls: Mutex<Vec<String>>,
    pub enable_calls: Mutex<Vec<String>>,
    pub exec_calls: Mutex<Vec<(String, Vec<String>)>>,
    pub exec_responses: Mutex<VecDeque<ExecOutput>>,
    pub dump_calls: Mutex<Vec<(String, Vec<String>, PathBuf)>>,
    pub restore_calls: Mutex<Vec<(String, Vec<String>, PathBuf)>>,
    pub hook_calls: Mutex<Vec<(PathBuf, PathBuf)>>,
    pub dump_content: Mutex<String>,
    pub fail_hook: Mutex<bool>,
}

impl MockDatabaseRuntime {
    pub fn new() -> Self {
        Self {
            dump_content: Mutex::new("-- mock database dump\nSELECT 1;\n".to_string()),
            ..Self::default()
        }
    }

    pub fn push_exec_response(&self, output: ExecOutput) {
        self.exec_responses.lock().unwrap().push_back(output);
    }

    pub fn set_dump_content(&self, content: &str) {
        *self.dump_content.lock().unwrap() = content.to_string();
    }

    pub fn set_fail_hook(&self, fail: bool) {
        *self.fail_hook.lock().unwrap() = fail;
    }

    pub fn exec_call_count(&self) -> usize {
        self.exec_calls.lock().unwrap().len()
    }

    pub fn exec_args_containing(&self, needle: &str) -> bool {
        self.exec_calls
            .lock()
            .unwrap()
            .iter()
            .any(|(_, args)| args.iter().any(|a| a.contains(needle)))
    }

    pub fn last_exec_args(&self) -> Option<Vec<String>> {
        self.exec_calls
            .lock()
            .unwrap()
            .last()
            .map(|(_, args)| args.clone())
    }
}

impl DatabaseRuntime for MockDatabaseRuntime {
    fn pull_image(&self, image: &str) -> Result<()> {
        self.pull_calls.lock().unwrap().push(image.to_string());
        Ok(())
    }

    fn daemon_reload(&self) -> Result<()> {
        *self.daemon_reload_calls.lock().unwrap() += 1;
        Ok(())
    }

    fn start_unit(&self, unit: &str) -> Result<()> {
        self.start_calls.lock().unwrap().push(unit.to_string());
        Ok(())
    }

    fn enable_unit(&self, unit: &str) -> Result<()> {
        self.enable_calls.lock().unwrap().push(unit.to_string());
        Ok(())
    }

    fn exec_capture(&self, container: &str, args: &[String]) -> Result<ExecOutput> {
        self.exec_calls
            .lock()
            .unwrap()
            .push((container.to_string(), args.to_vec()));
        let response = self.exec_responses.lock().unwrap().pop_front();
        Ok(response.unwrap_or_else(|| ExecOutput::ok("")))
    }

    fn dump_gzip(&self, container: &str, args: &[String], output: &Path) -> Result<()> {
        self.dump_calls
            .lock()
            .unwrap()
            .push((container.to_string(), args.to_vec(), output.to_path_buf()));
        let content = self.dump_content.lock().unwrap().clone();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(content.as_bytes())
            .map_err(|e| HostctlError::io_error(format!("mock gzip write failed: {}", e)))?;
        let bytes = encoder
            .finish()
            .map_err(|e| HostctlError::io_error(format!("mock gzip finish failed: {}", e)))?;
        crate::core::fs::write_secret(output, &bytes)
    }

    fn restore_gzip(&self, container: &str, args: &[String], input: &Path) -> Result<()> {
        self.restore_calls
            .lock()
            .unwrap()
            .push((container.to_string(), args.to_vec(), input.to_path_buf()));
        Ok(())
    }

    fn run_external_hook(&self, hook: &Path, backup_file: &Path) -> Result<()> {
        self.hook_calls
            .lock()
            .unwrap()
            .push((hook.to_path_buf(), backup_file.to_path_buf()));
        if *self.fail_hook.lock().unwrap() {
            return Err(HostctlError::io_error("mock external hook failure"));
        }
        Ok(())
    }
}
