//! Docker-only noVNC frontend. Never accept a target host from the browser.
use axum::{
    Router,
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    http::{HeaderMap, StatusCode, header},
    response::Response,
    routing::get,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tower_http::services::ServeDir;

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--wait-ready") {
        for _ in 0..50 {
            if TcpStream::connect("127.0.0.1:6080").await.is_ok() {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        return Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "noVNC is unavailable",
        ));
    }
    std::fs::metadata("/usr/share/novnc/vnc.html")?;
    let app = Router::new()
        .route("/websockify", get(upgrade))
        .fallback_service(ServeDir::new("/usr/share/novnc"));
    axum::serve(TcpListener::bind("0.0.0.0:6080").await?, app).await
}

async fn upgrade(headers: HeaderMap, ws: WebSocketUpgrade) -> Result<Response, StatusCode> {
    // The passwordless demo is only published on the host loopback. Reject
    // cross-origin WebSockets, including sites trying to reach localhost.
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .ok_or(StatusCode::FORBIDDEN)?;
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    let name = host.split(':').next().unwrap_or_default();
    if !matches!(name, "127.0.0.1" | "localhost")
        || origin.and_then(|s| s.strip_prefix("http://")) != Some(host)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(ws
        .protocols(["binary"])
        .max_message_size(16 * 1024 * 1024)
        .on_upgrade(|socket| async move {
            let _ = relay(socket).await;
        }))
}

async fn relay(mut socket: WebSocket) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut vnc = TcpStream::connect("127.0.0.1:5900").await?;
    vnc.set_nodelay(true)?;
    let mut buf = vec![0; 64 * 1024];
    loop {
        tokio::select! {
            frame = socket.recv() => match frame.transpose()? {
                Some(Message::Binary(bytes)) => vnc.write_all(&bytes).await?,
                Some(Message::Ping(_)|Message::Pong(_)) => (),
                _ => break,
            },
            n = vnc.read(&mut buf) => {
                let n = n?;
                if n == 0 {break}
                socket.send(Message::Binary(buf[..n].to_vec().into())).await?;
            }
        }
    }
    Ok(())
}
