//! Private request/reply channel for the macOS Docker preview.
use std::{
    io::{self, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    time::Duration,
};

fn path() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    dir.is_absolute().then(|| dir.join("vetrune-host-gpu"))
}

pub(crate) fn serve() -> io::Result<()> {
    let path = path().ok_or_else(|| io::Error::other("Missing runtime directory"))?;
    let listener = UnixListener::bind(&path)?;
    let result = (|| {
        for stream in listener.incoming() {
            let mut stream = stream?;
            io::stdout().write_all(&[1])?;
            io::stdout().flush()?;
            let mut reply = [0; 16];
            io::stdin().read_exact(&mut reply)?;
            let _ = stream.write_all(&reply);
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(path);
    result
}

pub(super) fn sample() -> Option<(f64, Option<u64>)> {
    let mut socket = UnixStream::connect(path()?).ok()?;
    socket
        .set_read_timeout(Some(Duration::from_millis(400)))
        .ok()?;
    let mut data = [0; 16];
    socket.read_exact(&mut data).ok()?;
    let load = u64::from_le_bytes(data[..8].try_into().ok()?);
    let used = u64::from_le_bytes(data[8..].try_into().ok()?);
    (load <= 100).then_some((load as f64, (used != u64::MAX).then_some(used)))
}
