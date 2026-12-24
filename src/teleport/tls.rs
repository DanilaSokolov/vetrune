//! One fresh TLS 1.3 raw public key per invitation. Discovery is unauthenticated.
//! The humans authenticate the connection by comparing the two TLS exporters.
use super::Result;
use ring::{digest, rand::SystemRandom, signature::Ed25519KeyPair};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, Error, ServerConfig, ServerConnection,
    SignatureScheme, StreamOwned,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::verify_tls13_signature_with_raw_key,
    pki_types::{
        CertificateDer, PrivatePkcs8KeyDer, ServerName, SubjectPublicKeyInfoDer, UnixTime,
    },
    server::AlwaysResolvesServerRawPublicKeys,
    sign::CertifiedKey,
};
use std::{net::TcpStream, sync::Arc};

// Keep the same provider as Mail. This provider supports classical TLS 1.3 only.
pub(super) fn default_provider() -> rustls::crypto::CryptoProvider {
    #[allow(deprecated)]
    rustls::crypto::ring::default_provider()
}

fn fingerprint(bytes: &[u8]) -> String {
    digest::digest(&digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn identity() -> Result<(Arc<ServerConfig>, String)> {
    let secret =
        Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(|_| "no random key")?;
    let key = rustls::crypto::ring::sign::any_supported_type(
        &PrivatePkcs8KeyDer::from(secret.as_ref()).into(),
    )?;
    let public = key.public_key().ok_or("no public key")?.as_ref().to_vec();
    let pin = fingerprint(&public);
    let resolver = AlwaysResolvesServerRawPublicKeys::new(Arc::new(CertifiedKey::new(
        vec![public.into()],
        key,
    )));
    let mut cfg = ServerConfig::builder_with_provider(Arc::new(default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(resolver));
    cfg.send_tls13_tickets = 0;
    Ok((Arc::new(cfg), pin))
}

#[derive(Debug)]
struct Pin(String);
impl ServerCertVerifier for Pin {
    fn requires_raw_public_keys(&self) -> bool {
        true
    }
    fn verify_server_cert(
        &self,
        key: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, Error> {
        if !chain.is_empty() || fingerprint(key.as_ref()) != self.0 {
            return Err(Error::General("Teleport key changed".into()));
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.3 required".into()))
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        key: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature_with_raw_key(
            msg,
            &SubjectPublicKeyInfoDer::from(key.as_ref()),
            sig,
            &default_provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}

pub(super) fn server(
    sock: TcpStream,
    config: Arc<ServerConfig>,
) -> Result<StreamOwned<ServerConnection, TcpStream>> {
    Ok(StreamOwned::new(ServerConnection::new(config)?, sock))
}

pub(super) fn client(
    sock: TcpStream,
    pin: String,
) -> Result<StreamOwned<ClientConnection, TcpStream>> {
    let config = ClientConfig::builder_with_provider(Arc::new(default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pin(pin)))
        .with_no_client_auth();
    Ok(StreamOwned::new(
        ClientConnection::new(Arc::new(config), "teleport.invalid".try_into()?)?,
        sock,
    ))
}
