//! Temporary BlueZ Agent1 implementation used while pairing one device.
//!
//! The agent is registered on the system bus only for the lifetime of a
//! `PairSession`. Every request is checked against the requested device and
//! must receive an explicit decision from Vetrune's UI. Dropping or cancelling
//! the session rejects pending requests and unregisters the agent.

use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

use std::thread;

use zbus::{
    DBusError,
    blocking::{Connection, Proxy},
    interface,
    message::Header,
    names::OwnedUniqueName,
    zvariant::OwnedObjectPath,
};

use futures_lite::future;

const BLUEZ: &str = "org.bluez";
const AGENT_MANAGER_PATH: &str = "/org/bluez";
const AGENT_MANAGER_IFACE: &str = "org.bluez.AgentManager1";
const DEVICE_IFACE: &str = "org.bluez.Device1";
const AGENT_PATH: &str = "/com/vetrune/BluetoothAgent";
const AGENT_CAPABILITY: &str = "KeyboardDisplay";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Clone, Debug)]
pub enum AgentRequest {
    RequestPinCode {
        address: String,
    },
    RequestPasskey {
        address: String,
    },
    DisplayPinCode {
        address: String,
        pin: String,
    },
    DisplayPasskey {
        address: String,
        passkey: u32,
        entered: u16,
    },
    RequestConfirmation {
        address: String,
        passkey: u32,
    },
    RequestAuthorization {
        address: String,
    },
    AuthorizeService {
        address: String,
        uuid: String,
    },
}

#[derive(Clone, Debug)]
pub enum AgentDecision {
    Accept,
    Reject,
    PinCode(String),
    Passkey(u32),
}

#[derive(Debug)]
pub struct PairSession {
    requests: async_channel::Receiver<AgentRequest>,
    decisions: async_channel::Sender<AgentDecision>,
    result: Receiver<Result<(), String>>,
    cancelled: async_channel::Sender<()>,
}

impl PairSession {
    pub fn try_request(&self) -> Option<AgentRequest> {
        match self.requests.try_recv() {
            Ok(request) => Some(request),
            Err(async_channel::TryRecvError::Empty | async_channel::TryRecvError::Closed) => None,
        }
    }

    pub fn respond(&self, decision: AgentDecision) -> Result<(), String> {
        self.decisions
            .try_send(decision)
            .map_err(|_| "Bluetooth pairing ended".to_owned())
    }

    pub fn try_result(&self) -> Option<Result<(), String>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("Bluetooth operation failed".into())),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.close();
        let _ = self.decisions.try_send(AgentDecision::Reject);
    }
}

impl Drop for PairSession {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Debug, DBusError)]
#[zbus(prefix = "org.bluez.Error", impl_display = true)]
enum AgentError {
    Rejected(String),
    Canceled(String),
    NotAuthorized(String),
}

struct Agent {
    target: OwnedObjectPath,
    address: String,
    bluez_sender: OwnedUniqueName,
    requests: async_channel::Sender<AgentRequest>,
    decisions: async_channel::Receiver<AgentDecision>,
    cancelled: async_channel::Receiver<()>,
}

impl Agent {
    fn check_sender(&self, header: &Header<'_>) -> Result<(), AgentError> {
        let sender = header
            .sender()
            .ok_or_else(|| AgentError::NotAuthorized("missing D-Bus sender".into()))?;
        if sender.as_str() != self.bluez_sender.as_str() {
            return Err(AgentError::NotAuthorized(
                "only the active org.bluez owner may use this agent".into(),
            ));
        }
        Ok(())
    }

    fn check(&self, device: &OwnedObjectPath, header: &Header<'_>) -> Result<String, AgentError> {
        self.check_sender(header)?;
        if device != &self.target {
            return Err(AgentError::Rejected(
                "pairing request is for another device".into(),
            ));
        }
        if self.cancelled.is_closed() {
            return Err(AgentError::Canceled("pairing cancelled".into()));
        }
        Ok(self.address.clone())
    }

    async fn wait(&self, request: AgentRequest) -> Result<AgentDecision, AgentError> {
        if self.requests.send(request).await.is_err() {
            return Err(AgentError::Canceled("Vetrune pairing window closed".into()));
        }
        enum Decision {
            Received(Result<AgentDecision, async_channel::RecvError>),
            TimedOut,
        }
        let receiver = self.decisions.clone();
        let decision = future::race(
            async move { Decision::Received(receiver.recv().await) },
            async {
                async_io::Timer::after(REQUEST_TIMEOUT).await;
                Decision::TimedOut
            },
        )
        .await;
        let decision = match decision {
            Decision::Received(Ok(decision)) => decision,
            Decision::Received(Err(_)) => {
                self.cancelled.close();
                return Err(AgentError::Canceled("Vetrune pairing window closed".into()));
            }
            Decision::TimedOut => {
                self.cancelled.close();
                return Err(AgentError::Canceled("pairing request timed out".into()));
            }
        };
        match decision {
            AgentDecision::Reject => {
                self.cancelled.close();
                Err(AgentError::Rejected("pairing rejected by the user".into()))
            }
            accepted => Ok(accepted),
        }
    }
}

#[interface(name = "org.bluez.Agent1")]
impl Agent {
    async fn release(&self, #[zbus(header)] header: Header<'_>) -> Result<(), AgentError> {
        self.check_sender(&header)?;
        Ok(())
    }

    async fn request_pin_code(
        &self,
        device: OwnedObjectPath,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<String, AgentError> {
        let address = self.check(&device, &header)?;
        match self.wait(AgentRequest::RequestPinCode { address }).await? {
            // Legacy Bluetooth PINs are 1–16 printable ASCII characters;
            // unlike a passkey they are not required to be numeric.
            AgentDecision::PinCode(pin)
                if (1..=16).contains(&pin.len())
                    && pin.bytes().all(|byte| byte.is_ascii_graphic()) =>
            {
                Ok(pin)
            }
            _ => Err(AgentError::Rejected("invalid PIN response".into())),
        }
    }

    async fn display_pin_code(
        &self,
        device: OwnedObjectPath,
        pin: String,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), AgentError> {
        let address = self.check(&device, &header)?;
        let _ = self
            .requests
            .send(AgentRequest::DisplayPinCode { address, pin })
            .await;
        Ok(())
    }

    async fn request_passkey(
        &self,
        device: OwnedObjectPath,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<u32, AgentError> {
        let address = self.check(&device, &header)?;
        match self.wait(AgentRequest::RequestPasskey { address }).await? {
            AgentDecision::Passkey(key) if key <= 999_999 => Ok(key),
            _ => Err(AgentError::Rejected("invalid passkey response".into())),
        }
    }

    async fn display_passkey(
        &self,
        device: OwnedObjectPath,
        passkey: u32,
        entered: u16,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), AgentError> {
        let address = self.check(&device, &header)?;
        let _ = self
            .requests
            .send(AgentRequest::DisplayPasskey {
                address,
                passkey,
                entered,
            })
            .await;
        Ok(())
    }

    async fn request_confirmation(
        &self,
        device: OwnedObjectPath,
        passkey: u32,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), AgentError> {
        let address = self.check(&device, &header)?;
        match self
            .wait(AgentRequest::RequestConfirmation { address, passkey })
            .await?
        {
            AgentDecision::Accept => Ok(()),
            _ => Err(AgentError::Rejected("numeric confirmation rejected".into())),
        }
    }

    async fn request_authorization(
        &self,
        device: OwnedObjectPath,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), AgentError> {
        let address = self.check(&device, &header)?;
        match self
            .wait(AgentRequest::RequestAuthorization { address })
            .await?
        {
            AgentDecision::Accept => Ok(()),
            _ => Err(AgentError::Rejected("authorization rejected".into())),
        }
    }

    async fn authorize_service(
        &self,
        device: OwnedObjectPath,
        uuid: String,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), AgentError> {
        let address = self.check(&device, &header)?;
        match self
            .wait(AgentRequest::AuthorizeService { address, uuid })
            .await?
        {
            AgentDecision::Accept => Ok(()),
            _ => Err(AgentError::NotAuthorized(
                "service authorization rejected".into(),
            )),
        }
    }

    async fn cancel(&self, #[zbus(header)] header: Header<'_>) -> Result<(), AgentError> {
        self.check_sender(&header)?;
        self.cancelled.close();
        Ok(())
    }
}

pub fn start(address: &str) -> Result<PairSession, String> {
    validate_address(address)?;
    {
        let (request_tx, request_rx) = async_channel::bounded(16);
        let (decision_tx, decision_rx) = async_channel::bounded(1);
        let (result_tx, result_rx) = mpsc::channel();
        let (cancelled, worker_cancelled) = async_channel::bounded(1);
        let target = address.to_ascii_uppercase();
        thread::spawn(move || {
            let result = pair_worker(target, request_tx, decision_rx, worker_cancelled);
            let _ = result_tx.send(result);
        });
        Ok(PairSession {
            requests: request_rx,
            decisions: decision_tx,
            result: result_rx,
            cancelled,
        })
    }
}

fn pair_worker(
    address: String,
    requests: async_channel::Sender<AgentRequest>,
    decisions: async_channel::Receiver<AgentDecision>,
    cancelled: async_channel::Receiver<()>,
) -> Result<(), String> {
    let connection = zbus::blocking::connection::Builder::system()
        .map_err(|error| error.to_string())?
        .method_timeout(Duration::from_secs(130))
        .build()
        .map_err(|error| format!("Bluetooth system bus unavailable: {error}"))?;
    let dbus = Proxy::new(
        &connection,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )
    .map_err(|error| format!("cannot connect to D-Bus daemon: {error}"))?;
    let bluez_sender: OwnedUniqueName = dbus
        .call("GetNameOwner", &(BLUEZ,))
        .map_err(|error| format!("BlueZ is not available: {error}"))?;
    let path = crate::radios::bluez_path(&connection, &address)?;
    if cancelled.is_closed() {
        return Err("Bluetooth pairing cancelled".into());
    }
    let agent = Agent {
        target: path.clone(),
        address,
        bluez_sender,
        requests,
        decisions,
        cancelled: cancelled.clone(),
    };
    connection
        .object_server()
        .at(AGENT_PATH, agent)
        .map_err(|error| format!("cannot register Bluetooth agent: {error}"))?;
    let manager = Proxy::new(&connection, BLUEZ, AGENT_MANAGER_PATH, AGENT_MANAGER_IFACE)
        .map_err(|error| error.to_string())?;
    let agent_path: OwnedObjectPath = AGENT_PATH
        .try_into()
        .map_err(|error| format!("invalid Bluetooth agent path: {error}"))?;
    manager
        .call::<_, _, ()>("RegisterAgent", &(&agent_path, AGENT_CAPABILITY))
        .map_err(|error| format!("BlueZ rejected the pairing agent: {error}"))?;
    let result = (|| {
        let device = Proxy::new(&connection, BLUEZ, path.as_str(), DEVICE_IFACE)
            .map_err(|error| error.to_string())?;
        if cancelled.is_closed() {
            return Err("Bluetooth pairing cancelled".into());
        }
        let pair = async { Some(device.inner().call::<_, _, ()>("Pair", &()).await) };
        let stop = async {
            future::or(
                async {
                    let _ = cancelled.recv().await;
                },
                async {
                    async_io::Timer::after(Duration::from_secs(120)).await;
                },
            )
            .await;
            None
        };
        match async_io::block_on(future::or(pair, stop)) {
            Some(Ok(())) => Ok(()),
            Some(Err(err)) => Err(format!("Bluetooth pairing failed: {err}")),
            None => {
                let _ = device.call::<_, _, ()>("CancelPairing", &());
                Err("Bluetooth pairing cancelled".into())
            }
        }
    })();

    let _ = manager.call::<_, _, ()>("UnregisterAgent", &(&agent_path,));
    let _ = connection.object_server().remove::<Agent, _>(AGENT_PATH);
    result
}

pub fn set_trusted(address: &str, trusted: bool) -> Result<(), String> {
    validate_address(address)?;
    {
        let connection = Connection::system().map_err(|error| error.to_string())?;
        let path = crate::radios::bluez_path(&connection, address)?;
        let device = Proxy::new(&connection, BLUEZ, path.as_str(), DEVICE_IFACE)
            .map_err(|error| error.to_string())?;
        device
            .set_property("Trusted", trusted)
            .map_err(|error| format!("cannot change Bluetooth trust: {error}"))
    }
}

pub fn forget(address: &str) -> Result<(), String> {
    validate_address(address)?;
    {
        let connection = Connection::system().map_err(|error| error.to_string())?;
        let path = crate::radios::bluez_path(&connection, address)?;
        let device = Proxy::new(&connection, BLUEZ, path.as_str(), DEVICE_IFACE)
            .map_err(|error| error.to_string())?;
        let adapter: OwnedObjectPath = device
            .get_property("Adapter")
            .map_err(|error| error.to_string())?;
        let proxy = Proxy::new(&connection, BLUEZ, adapter.as_str(), "org.bluez.Adapter1")
            .map_err(|error| error.to_string())?;
        proxy
            .call::<_, _, ()>("RemoveDevice", &(&path,))
            .map_err(|error| format!("cannot forget Bluetooth device: {error}"))
    }
}

fn validate_address(address: &str) -> Result<(), String> {
    if address.len() != 17
        || !address
            .split(':')
            .all(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("invalid Bluetooth address".into());
    }
    Ok(())
}
