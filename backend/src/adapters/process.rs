//! Child-process runner with streaming line callbacks, process-group signals
//! (cancel / pause / resume on Unix), timeout handling and kill-on-drop.

use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::Notify;

use super::AdapterEvent;

pub struct ProcessControl {
    pid: AtomicU32,
    cancelled: AtomicBool,
    paused: AtomicBool,
    notify: Notify,
}

impl Default for ProcessControl {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessControl {
    pub fn new() -> Self {
        Self {
            pid: AtomicU32::new(0),
            cancelled: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            notify: Notify::new(),
        }
    }

    fn set_pid(&self, pid: u32) {
        self.pid.store(pid, Ordering::SeqCst);
    }

    pub fn request_cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        self.notify.notified().await;
    }

    pub fn pause(&self) -> Result<(), String> {
        #[cfg(unix)]
        {
            let pid = self.pid.load(Ordering::SeqCst);
            if pid == 0 {
                return Err("no active process".into());
            }
            let rc = unsafe { libc::kill(-(pid as i32), libc::SIGSTOP) };
            if rc == 0 {
                self.paused.store(true, Ordering::SeqCst);
                Ok(())
            } else {
                Err(format!(
                    "SIGSTOP failed: {}",
                    std::io::Error::last_os_error()
                ))
            }
        }
        #[cfg(not(unix))]
        {
            Err("pause is only supported on Unix in this build".into())
        }
    }

    pub fn resume(&self) -> Result<(), String> {
        #[cfg(unix)]
        {
            let pid = self.pid.load(Ordering::SeqCst);
            if pid == 0 {
                return Err("no active process".into());
            }
            let rc = unsafe { libc::kill(-(pid as i32), libc::SIGCONT) };
            if rc == 0 {
                self.paused.store(false, Ordering::SeqCst);
                Ok(())
            } else {
                Err(format!(
                    "SIGCONT failed: {}",
                    std::io::Error::last_os_error()
                ))
            }
        }
        #[cfg(not(unix))]
        {
            Err("resume is only supported on Unix in this build".into())
        }
    }
}

pub struct ProcessSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: Vec<(String, String)>,
    pub stdin_text: Option<String>,
    pub timeout_sec: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ProcessOutcome {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub cancelled: bool,
    pub spawn_error: Option<String>,
    pub duration_ms: i64,
}

pub type LineCallback = Arc<dyn Fn(&str) + Send + Sync>;

fn signal_group(pid: u32, sig: i32) {
    #[cfg(unix)]
    unsafe {
        let _ = libc::kill(-(pid as i32), sig);
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, sig);
    }
}

/// Run a child process. `on_stdout_line` defaults to forwarding log events to `tx`.
pub async fn run_process(
    spec: ProcessSpec,
    tx: Option<UnboundedSender<AdapterEvent>>,
    ctl: Arc<ProcessControl>,
    on_stdout_line: Option<LineCallback>,
    on_stderr_line: Option<LineCallback>,
) -> ProcessOutcome {
    let start = Instant::now();
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args);
    if let Some(cwd) = &spec.cwd {
        cmd.current_dir(cwd);
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    cmd.stdin(if spec.stdin_text.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.kill_on_drop(true);
    #[cfg(unix)]
    {
        // Start a new session / process group so signals hit the whole tree.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return ProcessOutcome {
                spawn_error: Some(format!("failed to spawn `{}`: {e}", spec.program)),
                duration_ms: start.elapsed().as_millis() as i64,
                ..Default::default()
            };
        }
    };

    let pid = child.id().unwrap_or(0);
    if pid != 0 {
        ctl.set_pid(pid);
    }

    if let (Some(text), Some(mut stdin)) = (&spec.stdin_text, child.stdin.take()) {
        let _ = stdin.write_all(text.as_bytes()).await;
        let _ = stdin.write_all(b"\n").await;
        let _ = stdin.shutdown().await;
    }

    let stdout_buf = Arc::new(tokio::sync::Mutex::new(String::new()));
    let stderr_buf = Arc::new(tokio::sync::Mutex::new(String::new()));

    let mut out_task = {
        let buf = stdout_buf.clone();
        let tx = tx.clone();
        let cb = on_stdout_line.clone();
        let stdout = child.stdout.take();
        tokio::spawn(async move {
            let Some(stdout) = stdout else { return };
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                {
                    let mut b = buf.lock().await;
                    b.push_str(&line);
                    b.push('\n');
                }
                match &cb {
                    Some(cb) => cb(&line),
                    None => {
                        if let Some(tx) = &tx {
                            let _ = tx.send(AdapterEvent::Log(line));
                        }
                    }
                }
            }
        })
    };

    let mut err_task = {
        let buf = stderr_buf.clone();
        let tx = tx.clone();
        let cb = on_stderr_line.clone();
        let stderr = child.stderr.take();
        tokio::spawn(async move {
            let Some(stderr) = stderr else { return };
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                {
                    let mut b = buf.lock().await;
                    b.push_str(&line);
                    b.push('\n');
                }
                match &cb {
                    Some(cb) => cb(&line),
                    None => {
                        if let Some(tx) = &tx {
                            let _ = tx.send(AdapterEvent::LogErr(line));
                        }
                    }
                }
            }
        })
    };

    let mut timed_out = false;
    let mut cancelled = false;
    let timeout = Duration::from_secs(spec.timeout_sec.max(1));
    let exit_status: Option<std::process::ExitStatus>;

    {
        let sleep = tokio::time::sleep(timeout);
        tokio::pin!(sleep);
        tokio::select! {
            res = child.wait() => {
                exit_status = res.ok();
            }
            _ = &mut sleep => {
                timed_out = true;
                signal_group(pid, libc::SIGTERM);
                match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
                    Ok(res) => exit_status = res.ok(),
                    Err(_) => {
                        let _ = child.start_kill();
                        // Killing only the direct child leaves descendants in
                        // its process group able to hold stdout/stderr pipes
                        // open; kill the whole group as well.
                        signal_group(pid, libc::SIGKILL);
                        exit_status = child.wait().await.ok();
                    }
                }
            }
            _ = ctl.cancelled() => {
                cancelled = true;
                signal_group(pid, libc::SIGTERM);
                match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
                    Ok(res) => exit_status = res.ok(),
                    Err(_) => {
                        let _ = child.start_kill();
                        // Killing only the direct child leaves descendants in
                        // its process group able to hold stdout/stderr pipes
                        // open; kill the whole group as well.
                        signal_group(pid, libc::SIGKILL);
                        exit_status = child.wait().await.ok();
                    }
                }
            }
        }
    }

    // A child can exit while a background descendant still inherited its
    // stdout/stderr pipes, which would make these readers wait forever.
    // Give normal output a short drain window, then abort the readers.
    if tokio::time::timeout(Duration::from_secs(1), &mut out_task)
        .await
        .is_err()
    {
        out_task.abort();
        let _ = out_task.await;
    }
    if tokio::time::timeout(Duration::from_secs(1), &mut err_task)
        .await
        .is_err()
    {
        err_task.abort();
        let _ = err_task.await;
    }

    let stdout = stdout_buf.lock().await.clone();
    let stderr = stderr_buf.lock().await.clone();

    ProcessOutcome {
        exit_code: exit_status.and_then(|s| s.code()),
        stdout,
        stderr,
        timed_out,
        cancelled,
        spawn_error: None,
        duration_ms: start.elapsed().as_millis() as i64,
    }
}

pub fn tail(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let skip = trimmed.chars().count() - max_chars;
    trimmed.chars().skip(skip).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_kills_stubborn_group_and_does_not_hang_on_inherited_pipes() {
        let spec = ProcessSpec {
            program: "sh".into(),
            args: vec![
                "-c".into(),
                "trap '' TERM; (trap '' TERM; sleep 30) & wait".into(),
            ],
            cwd: None,
            env: vec![],
            stdin_text: None,
            timeout_sec: 1,
        };
        let started = Instant::now();
        let outcome = tokio::time::timeout(
            Duration::from_secs(7),
            run_process(spec, None, Arc::new(ProcessControl::new()), None, None),
        )
        .await
        .expect("run_process must return even when a descendant inherited the pipes");
        assert!(outcome.timed_out);
        assert!(started.elapsed() < Duration::from_secs(7));
    }
}
