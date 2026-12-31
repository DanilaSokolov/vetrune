//! Bounded subprocess bridge for Settings workers. No shell or argument logging.
#[cfg(target_os = "linux")]
pub(crate) fn run(
    program: &str,
    args: &[&str],
    input: Option<&[u8]>,
    timeout_secs: u64,
) -> Result<String, String> {
    use crate::i18n::tr;
    use async_process::{Command, Stdio};
    use futures_lite::{AsyncReadExt, AsyncWriteExt, future};
    use std::time::Duration;

    const LIMIT: usize = 8 * 1024 * 1024;
    async_io::block_on(async {
        let mut child = Command::new(program)
            .args(args)
            .env("LC_ALL", "C.UTF-8")
            .env("NO_COLOR", "1")
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| format!("{program} — {}", tr("device.missing")))?;
        let mut stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let task = async {
            let write = async move {
                if let (Some(mut pipe), Some(bytes)) = (stdin.take(), input) {
                    pipe.write_all(bytes).await?;
                }
                Ok::<_, std::io::Error>(())
            };
            let mut out = Vec::new();
            let mut err = Vec::new();
            let read = async {
                let (n, m) = future::zip(
                    stdout.take(LIMIT as u64 + 1).read_to_end(&mut out),
                    stderr.take(16385).read_to_end(&mut err),
                )
                .await;
                if n? > LIMIT || m? > 16384 {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                Ok::<_, std::io::Error>(())
            };
            let (written, read) = future::zip(write, read).await;
            if read.is_err() || written.is_err() {
                return Err(tr("device.io").into());
            }
            if !child.status().await.is_ok_and(|s| s.success()) {
                // Never expose prompts, input or error strings from secret-bearing calls.
                if input.is_some() || err.is_empty() {
                    return Err(format!("{program} — {}", tr("device.failed")));
                }
                let detail: String = String::from_utf8_lossy(&err)
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(240)
                    .collect();
                return Err(detail);
            }
            String::from_utf8(out).map_err(|_| tr("device.io").to_owned())
        };
        future::or(task, async {
            async_io::Timer::after(Duration::from_secs(timeout_secs)).await;
            Err(format!("{program} — {}", tr("device.timeout")))
        })
        .await
    })
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn run(_: &str, _: &[&str], _: Option<&[u8]>, _: u64) -> Result<String, String> {
    Err(crate::i18n::tr("device.linux").into())
}

// One subscription per visible device panel. Dropping the receiver interrupts a
// blocked read and drops the child process, including on window close.
#[cfg(target_os = "linux")]
pub(crate) fn subscribe(
    ctx: eframe::egui::Context,
    program: &'static str,
    argument: &'static str,
    accept: fn(&str) -> bool,
) -> Option<async_channel::Receiver<()>> {
    use async_process::{Command, Stdio};
    use futures_lite::{AsyncBufReadExt, StreamExt, future, io::BufReader};
    use std::os::unix::process::CommandExt;

    let (tx, rx) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name(format!("vetrune-{program}-events"))
        .spawn(move || {
            let listen = async {
                let parent = std::process::id() as libc::pid_t;
                let mut command = std::process::Command::new(program);
                // Closing the entire app can end the subscription thread before
                // its futures drop. Also cover a parent exit just before prctl.
                // SAFETY: no allocation or locking between fork and exec.
                unsafe {
                    command.pre_exec(move || {
                        if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                        if libc::getppid() != parent {
                            return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                        }
                        Ok(())
                    });
                }
                let mut child = Command::from(command)
                    .arg(argument)
                    .env("LC_ALL", "C")
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .stdout(Stdio::piped())
                    .kill_on_drop(true)
                    .spawn()?;
                let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
                while let Some(line) = lines.next().await {
                    if accept(&line?) && tx.try_send(()).is_ok() {
                        ctx.request_repaint_after(std::time::Duration::from_millis(80));
                    }
                }
                Ok::<_, std::io::Error>(())
            };
            let _ = async_io::block_on(future::or(listen, async {
                tx.closed().await;
                Ok(())
            }));
            if tx.close() {
                ctx.request_repaint();
            }
        })
        .ok()?;
    Some(rx)
}
