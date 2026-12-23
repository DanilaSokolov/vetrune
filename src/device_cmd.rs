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
