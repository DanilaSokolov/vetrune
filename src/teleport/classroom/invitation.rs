//! Offline invitation. The HTML file itself must reach the student through a
//! trusted channel. It pins the lesson certificate and contains no admission PIN.
use super::*;
use std::{io, path::PathBuf};
use tokio::{runtime::Runtime, sync::Semaphore, time::timeout};
use wtransport::{Endpoint, Identity, SendStream, ServerConfig, endpoint::IncomingSession};

type ConnectionResult<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const HANDSHAKE: Duration = Duration::from_secs(12);
const RESPONSE: Duration = Duration::from_secs(6);
const MAX_CONNECTIONS: usize = CAPACITY + 12;

impl ClassAccess {
    pub(in crate::teleport) fn save(&self) -> io::Result<PathBuf> {
        let ClassAccess::Invitation { ip, hash } = self else {
            return Err(io::Error::other("no invitation"));
        };
        let ip = ip.parse::<Ipv4Addr>().map_err(io::Error::other)?;
        let marker = "const invitation = null;";
        if hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || web::VIEWER.matches(marker).count() != 1
        {
            return Err(io::Error::other("invalid classroom invitation"));
        }
        let data = serde_json::json!({"ip": ip.to_string(), "hash": hash});
        let page = web::VIEWER.replacen(marker, &format!("const invitation = {data};"), 1);
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| io::Error::other("missing home"))?;
        let dir = home.join("Downloads");
        std::fs::create_dir_all(&dir)?;
        let mut file = tempfile::Builder::new()
            .prefix("Vetrune-Class-")
            .suffix(".html")
            .tempfile_in(dir)?;
        file.write_all(page.as_bytes())?;
        file.flush()?;
        let (_, path) = file.keep().map_err(|err| err.error)?;
        Ok(path)
    }
}

// One runtime per active lesson, never a persistent network service.
pub(super) struct Server {
    endpoint: Arc<Endpoint<wtransport::endpoint::endpoint_side::Server>>,
    accept_task: tokio::task::JoinHandle<()>,
    runtime: Runtime,
}
impl Drop for Server {
    fn drop(&mut self) {
        // wtransport expects accept() never to poll a closed endpoint.
        self.accept_task.abort();
        let _ = self.runtime.block_on(&mut self.accept_task);
        self.endpoint.close(0u32.into(), b"class ended");
        self.runtime.block_on(async {
            let _ = timeout(Duration::from_millis(250), self.endpoint.wait_idle()).await;
        });
    }
}

pub(super) fn start(room: Arc<Room>) -> Result<(ClassAccess, Server)> {
    let ip = room.lan.ip.to_string();
    let identity = Identity::self_signed_builder()
        .subject_alt_names([&ip])
        .not_before(time::OffsetDateTime::now_utc() - time::Duration::minutes(5))
        .validity_days(1)
        .build()
        .map_err(|_| "class-identity")?;
    let digest = identity.certificate_chain().as_slice()[0].hash();
    let hash: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();

    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    let socket = bind_local(socket, &room.lan, PORT).map_err(|_| "class-bind")?;
    socket.set_nonblocking(true)?;
    let mut transport = wtransport::quinn::TransportConfig::default();
    transport
        .max_concurrent_bidi_streams(4u32.into())
        .max_concurrent_uni_streams(8u32.into())
        .receive_window(262144u32.into())
        .stream_receive_window(65536u32.into());
    let mut config = ServerConfig::builder()
        .with_bind_socket(socket.into())
        .with_custom_transport(identity, transport)
        .max_idle_timeout(Some(Duration::from_secs(15)))?
        .build();
    config
        .quic_config_mut()
        .migration(false)
        .max_incoming(MAX_CONNECTIONS);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("teleport-quic")
        .enable_all()
        .build()?;
    let endpoint = {
        let _guard = runtime.enter();
        Arc::new(Endpoint::server(config).map_err(|_| "class-bind")?)
    };
    let server = endpoint.clone();
    let accept_task = runtime.spawn(async move {
        let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        loop {
            let incoming = server.accept().await;
            let SocketAddr::V4(peer) = incoming.remote_address() else {
                incoming.ignore();
                continue;
            };
            let ip = *peer.ip();
            if !room.lan.permits(ip) {
                incoming.ignore();
                continue;
            }
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                incoming.refuse();
                continue;
            };
            let room = room.clone();
            tokio::spawn(async move {
                let _slot = slot;
                let _ = serve(room, incoming, ip).await;
            });
        }
    });
    Ok((
        ClassAccess::Invitation { ip, hash },
        Server {
            endpoint,
            accept_task,
            runtime,
        },
    ))
}

async fn send(tx: &mut SendStream, payload: &[u8]) -> ConnectionResult<()> {
    tx.write_all(&u32::try_from(payload.len())?.to_be_bytes())
        .await?;
    tx.write_all(payload).await?;
    Ok(())
}

async fn serve(room: Arc<Room>, incoming: IncomingSession, ip: Ipv4Addr) -> ConnectionResult<()> {
    let (connection, mut tx, mut rx, pin) = timeout(HANDSHAKE, async {
        let request = incoming.await?;
        // An opaque file origin is a filter, not proof of identity. Trust comes
        // from the pinned certificate in the invitation and separate PIN.
        if request.authority() != room.authority
            || request.path() != "/watch"
            || !matches!(request.origin(), Some("null" | "file://"))
        {
            request.forbidden().await;
            return Err::<_, Box<dyn std::error::Error + Send + Sync>>("invalid request".into());
        }
        let connection = request.accept().await?;
        let (tx, mut rx) = connection.accept_bi().await?;
        let mut pin = [0u8; 8];
        rx.read_exact(&mut pin).await?;
        Ok((connection, tx, rx, pin))
    })
    .await??;
    if room.cancelled.load(Ordering::Acquire) || !room.lan.permits(ip) {
        return Ok(());
    }
    let result = room
        .state
        .lock()
        .unwrap()
        .admit(ip, std::str::from_utf8(&pin).unwrap_or(""));
    let _seat = Guest {
        room: room.clone(),
        tcp_id: None,
        admitted: result == "ok",
    };
    timeout(RESPONSE, send(&mut tx, result.as_bytes())).await??;
    if result != "ok" {
        let _ = timeout(RESPONSE, tx.finish()).await;
        return Ok(());
    }

    let mut seen = None;
    let mut updates = room.updates.subscribe();
    loop {
        if seen.is_some() {
            let _ = timeout(IDLE, updates.changed()).await;
        }
        let outbound = {
            let state = room.state.lock().unwrap();
            if state.stopped || room.cancelled.load(Ordering::Acquire) {
                break;
            }
            state.outbound(&mut seen)
        };
        if connection.remote_address().ip() != ip || !room.lan.permits(ip) {
            break;
        }
        timeout(RESPONSE, async {
            send(&mut tx, &outbound.into_data()).await?;
            let mut ack = [0u8; 1];
            rx.read_exact(&mut ack).await?;
            if ack != [1] {
                return Err("invalid acknowledgement".into());
            }
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
        })
        .await??;
    }
    Ok(())
}
