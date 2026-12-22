//! Blocking IMAPS and SMTP transport used by the Mail application.
//!
//! This module intentionally keeps credentials in function arguments only. It
//! does not cache them, log them, or retry a send whose result is uncertain.

use super::{Account, Draft, Message};
use imap::types::Flag;
use lettre::{
    Transport,
    message::{Mailbox, Message as LettreMessage, header::ContentType},
    transport::smtp::{SmtpTransport, authentication::Credentials},
};
use mailparse::{
    DispositionType, MailAddr, MailHeaderMap, ParsedMail, addrparse_header, dateparse,
    parse_headers, parse_mail,
};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName};
use std::{
    io,
    net::{TcpStream, ToSocketAddrs},
    sync::Arc,
    time::Duration,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const IO_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_MESSAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 256 * 1024;

type ImapStream = StreamOwned<ClientConnection, TcpStream>;

fn io_code(error: &io::Error) -> &'static str {
    if error.kind() == io::ErrorKind::InvalidData
        && error
            .get_ref()
            .is_some_and(|cause| cause.is::<rustls::Error>())
    {
        "tls"
    } else {
        "network"
    }
}

fn imap_code(error: &imap::Error) -> &'static str {
    match error {
        imap::Error::Io(error) => io_code(error),
        imap::Error::Bad(_) | imap::Error::No(_) => "protocol",
        imap::Error::ConnectionLost => "network",
        imap::Error::Parse(_) | imap::Error::Validate(_) | imap::Error::Append => "protocol",
        imap::Error::__Nonexhaustive => "protocol",
    }
}

fn valid_text(value: &str, max: usize) -> bool {
    value.len() <= max
        && !value
            .as_bytes()
            .iter()
            .any(|byte| *byte == b'\r' || *byte == b'\n')
}

fn validate_account(account: &Account) -> Result<(), &'static str> {
    if !valid_text(&account.email, 320)
        || !valid_text(&account.login, 320)
        || !valid_text(&account.imap, 255)
        || !valid_text(&account.smtp, 255)
        || account.email.is_empty()
        || account.imap.is_empty()
        || account.smtp.is_empty()
        || !account.email.contains('@')
    {
        return Err("protocol");
    }
    if account.imap_port == 0
        || account.smtp_port == 0
        || (account.smtp_port == 465 && account.starttls)
        || (account.smtp_port == 587 && !account.starttls)
    {
        return Err("protocol");
    }
    Ok(())
}

fn login_name(account: &Account) -> &str {
    if account.login.is_empty() {
        &account.email
    } else {
        &account.login
    }
}

fn connect_tcp(host: &str, port: u16) -> Result<TcpStream, &'static str> {
    let mut last = None;
    let addresses = (host, port).to_socket_addrs().map_err(|_| "network")?;
    for address in addresses {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => {
                stream
                    .set_read_timeout(Some(IO_TIMEOUT))
                    .map_err(|_| "network")?;
                stream
                    .set_write_timeout(Some(IO_TIMEOUT))
                    .map_err(|_| "network")?;
                return Ok(stream);
            }
            Err(error) => last = Some(error),
        }
    }
    Err(last.as_ref().map_or("network", io_code))
}

fn imap_session(
    account: &Account,
    password: &str,
) -> Result<imap::Session<ImapStream>, &'static str> {
    validate_account(account)?;
    if password.contains('\0') || password.len() > 4096 {
        return Err("protocol");
    }
    let tcp = connect_tcp(&account.imap, account.imap_port)?;
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|_| "tls")?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(account.imap.as_str())
        .map_err(|_| "tls")?
        .to_owned();
    let connection = ClientConnection::new(Arc::new(config), name).map_err(|_| "tls")?;
    let stream = StreamOwned::new(connection, tcp);
    let mut client = imap::Client::new(stream);
    client.read_greeting().map_err(|error| imap_code(&error))?;
    client
        .login(login_name(account), password)
        .map_err(|(error, _)| match error {
            imap::Error::No(_) | imap::Error::Bad(_) => "auth",
            _ => imap_code(&error),
        })
}

fn uid_validity(mailbox: &imap::types::Mailbox) -> Result<u32, &'static str> {
    mailbox.uid_validity.ok_or("protocol")
}

fn header_info(raw: &[u8], uid: u32, flags: &[Flag<'_>]) -> Result<Message, &'static str> {
    if raw.len() > MAX_HEADER_BYTES {
        return Err("oversize");
    }
    let (headers, _) = parse_headers(raw).map_err(|_| "protocol")?;
    let from_header = headers.get_first_header("From");
    let from_raw = headers.get_first_value("From").unwrap_or_default();
    let (from, address) = from_header
        .and_then(|header| addrparse_header(header).ok())
        .and_then(|addresses| {
            addresses.iter().find_map(|address| match address {
                MailAddr::Single(single) => Some((
                    single
                        .display_name
                        .clone()
                        .unwrap_or_else(|| single.addr.clone()),
                    single.addr.clone(),
                )),
                MailAddr::Group(group) => group.addrs.first().map(|single| {
                    (
                        single
                            .display_name
                            .clone()
                            .unwrap_or_else(|| single.addr.clone()),
                        single.addr.clone(),
                    )
                }),
            })
        })
        .unwrap_or_else(|| (from_raw.clone(), String::new()));
    let date = headers
        .get_first_value("Date")
        .and_then(|value| dateparse(&value).ok())
        .unwrap_or(0);
    Ok(Message {
        uid,
        from: clean_header(&from),
        address: clean_header(&address),
        subject: clean_header(&headers.get_first_value("Subject").unwrap_or_default()),
        date,
        unread: !flags.iter().any(|flag| matches!(flag, Flag::Seen)),
    })
}

fn clean_header(value: &str) -> String {
    value
        .replace(['\r', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn list(a: &Account, password: &str) -> Result<(u32, Vec<Message>), &'static str> {
    let mut session = imap_session(a, password)?;
    let mailbox = session
        .examine("INBOX")
        .map_err(|error| imap_code(&error))?;
    let validity = uid_validity(&mailbox)?;
    if mailbox.exists == 0 {
        let _ = session.logout();
        return Ok((validity, Vec::new()));
    }
    let start = mailbox.exists.saturating_sub(49).max(1);
    let end = mailbox.exists;
    let fetched = session
        .fetch(
            format!("{start}:{end}"),
            "(UID FLAGS BODY.PEEK[HEADER.FIELDS (FROM SUBJECT DATE)]<0.16384>)",
        )
        .map_err(|error| imap_code(&error))?;
    let mut messages = Vec::with_capacity(50);
    for fetch in fetched.iter() {
        // Unsolicited flag updates can be interleaved with the requested headers.
        let (Some(uid), Some(header)) = (fetch.uid, fetch.header()) else {
            continue;
        };
        messages.push(header_info(header, uid, fetch.flags())?);
    }
    if messages.is_empty() {
        return Err("protocol");
    }
    messages.sort_by_key(|message| std::cmp::Reverse(message.uid));
    let _ = session.logout();
    Ok((validity, messages))
}

fn html_to_text(value: &str) -> String {
    let mut output = String::with_capacity(value.len().min(MAX_MESSAGE_BYTES));
    let mut in_tag = false;
    let mut hidden = false;
    let mut tag = String::new();
    for character in value.chars() {
        if in_tag {
            if character == '>' {
                let lower = tag.trim().to_ascii_lowercase();
                let closing = lower.starts_with('/');
                let name = lower.trim_start_matches('/');
                let name = name.split_whitespace().next().unwrap_or_default();
                if name == "script" || name == "style" || name == "noscript" {
                    hidden = !closing;
                }
                if !hidden
                    && (name == "br"
                        || lower.starts_with("p")
                        || lower.starts_with("/p")
                        || lower.starts_with("div")
                        || lower.starts_with("/div")
                        || lower.starts_with("li")
                        || lower.starts_with("/li"))
                {
                    output.push('\n');
                }
                tag.clear();
                in_tag = false;
            } else if tag.len() < 64 {
                tag.push(character);
            }
            continue;
        }
        if character == '<' {
            in_tag = true;
        } else if !hidden {
            output.push(character);
        }
        if output.len() > MAX_MESSAGE_BYTES {
            break;
        }
    }
    decode_entities(&output)
        .replace('\r', "")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn decode_entities(value: &str) -> String {
    value
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn collect_body(part: &ParsedMail<'_>, plain: &mut Option<String>, html: &mut Option<String>) {
    if part.get_content_disposition().disposition == DispositionType::Attachment {
        return;
    }
    let mime = part.ctype.mimetype.to_ascii_lowercase();
    if mime == "text/plain" && plain.is_none() {
        if let Ok(value) = part.get_body() {
            *plain = Some(value);
        }
    } else if mime == "text/html" && html.is_none() {
        if let Ok(value) = part.get_body() {
            *html = Some(html_to_text(&value));
        }
    }
    for child in &part.subparts {
        collect_body(child, plain, html);
    }
}

fn mail_body(raw: &[u8]) -> Result<String, &'static str> {
    if raw.len() > MAX_MESSAGE_BYTES {
        return Err("oversize");
    }
    let parsed = parse_mail(raw).map_err(|_| "protocol")?;
    let mut plain = None;
    let mut html = None;
    collect_body(&parsed, &mut plain, &mut html);
    let body = plain.or(html).unwrap_or_default();
    if body.len() > MAX_MESSAGE_BYTES {
        return Err("oversize");
    }
    Ok(body)
}

pub fn read(a: &Account, password: &str, validity: u32, uid: u32) -> Result<String, &'static str> {
    if validity == 0 || uid == 0 {
        return Err("protocol");
    }
    let mut session = imap_session(a, password)?;
    let mailbox = session
        .examine("INBOX")
        .map_err(|error| imap_code(&error))?;
    if uid_validity(&mailbox)? != validity {
        let _ = session.logout();
        return Err("changed");
    }
    let size_fetch = session
        .uid_fetch(uid.to_string(), "(UID RFC822.SIZE)")
        .map_err(|error| imap_code(&error))?;
    let size = size_fetch
        .iter()
        .find(|message| message.uid == Some(uid))
        .and_then(|message| message.size)
        .ok_or("protocol")? as usize;
    if size > MAX_MESSAGE_BYTES {
        let _ = session.logout();
        return Err("oversize");
    }
    let body_fetch = session
        .uid_fetch(uid.to_string(), "(UID BODY.PEEK[]<0.5242881>)")
        .map_err(|error| imap_code(&error))?;
    let raw = body_fetch
        .iter()
        .find(|message| message.uid == Some(uid))
        .and_then(|message| message.body())
        .ok_or("protocol")?;
    let body = mail_body(raw)?;
    let _ = session.logout();
    Ok(body)
}

fn single_mailbox(value: &str) -> Result<Mailbox, &'static str> {
    if value.is_empty()
        || value.len() > 512
        || value.contains(['\r', '\n', ',', ';', '<', '>'])
        || value.chars().any(char::is_control)
    {
        return Err("address");
    }
    value.parse::<Mailbox>().map_err(|_| "address")
}

fn smtp_transport(a: &Account, password: &str) -> Result<SmtpTransport, &'static str> {
    let credentials = Credentials::new(login_name(a).to_owned(), password.to_owned());
    let builder = if a.starttls {
        SmtpTransport::starttls_relay(&a.smtp)
            .map_err(|_| "tls")?
            .port(a.smtp_port)
            .credentials(credentials)
    } else {
        SmtpTransport::relay(&a.smtp)
            .map_err(|_| "tls")?
            .port(a.smtp_port)
            .credentials(credentials)
    };
    Ok(builder.timeout(Some(IO_TIMEOUT)).build())
}

pub fn send(a: &Account, password: &str, draft: &Draft) -> Result<(), &'static str> {
    validate_account(a)?;
    if password.contains('\0') || password.len() > 4096 || !valid_text(&draft.subject, 998) {
        return Err("protocol");
    }
    if draft.body.len() > MAX_MESSAGE_BYTES || draft.body.contains('\0') {
        return Err("oversize");
    }
    let from = single_mailbox(&a.email)?;
    let to = single_mailbox(draft.to.trim())?;
    let email = LettreMessage::builder()
        .from(from)
        .to(to)
        .subject(&draft.subject)
        .date_now()
        .message_id(None)
        .header(ContentType::TEXT_PLAIN)
        .body(draft.body.clone())
        .map_err(|_| "address")?;
    let transport = smtp_transport(a, password)?;
    match transport.send(&email) {
        Ok(_) => Ok(()),
        Err(error) if error.is_tls() => Err("tls"),
        Err(error) if error.is_permanent() || error.is_transient() || error.is_response() => {
            Err("rejected")
        }
        Err(error) if error.is_timeout() => Err("uncertain"),
        Err(_) => Err("uncertain"),
    }
}
