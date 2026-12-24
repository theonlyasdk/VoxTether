use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rustls::{
    ClientConfig, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, ring, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpSocket, TcpStream},
    time::timeout,
};
use tokio_rustls::{TlsConnector, client::TlsStream};

pub const PORT: u16 = 41873;
pub const SERVICE: &str = "_voxtether._tcp.local.";
pub const PROTOCOL_VERSION: u32 = {
    let bytes = env!("VOXTETHER_PROTOCOL_VERSION").as_bytes();
    let mut value = 0u32;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b >= b'0' && b <= b'9' {
            value = value * 10 + (b - b'0') as u32;
        }
        i += 1;
    }
    if value == 0 { 1 } else { value }
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sample {
    S16,
    S24,
    S32,
    F32,
}

impl Sample {
    pub fn bytes(self) -> usize {
        match self {
            Self::S16 => 2,
            Self::S24 => 3,
            Self::S32 | Self::F32 => 4,
        }
    }

    pub fn unpack(self, bytes: &[u8]) -> f32 {
        let value = match self {
            Self::S16 => i16::from_le_bytes(bytes.try_into().unwrap()) as f32 / 32768.0,
            Self::S24 => {
                (i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) as f64 / 2147483648.0) as f32
            }
            Self::S32 => {
                (i32::from_le_bytes(bytes.try_into().unwrap()) as f64 / 2147483648.0) as f32
            }
            Self::F32 => f32::from_le_bytes(bytes.try_into().unwrap()),
        };
        if value.is_finite() { value } else { 0.0 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Format {
    pub rate: u32,
    pub channels: u16,
    pub sample: Sample,
    pub source: String,
    pub raw: bool,
    pub route: String,
    pub profile: String,
    pub mono_playout: bool,
    pub device_rate: Option<u32>,
    pub device_channels: Option<u16>,
    pub device_encoding: Option<Sample>,
    pub effects: String,
}

impl Format {
    pub fn frame_bytes(&self) -> usize {
        self.channels as usize * self.sample.bytes()
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            (8000..=384000).contains(&self.rate) && (1..=8).contains(&self.channels),
            "Unsupported audio format"
        );
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Peer {
    pub name: String,
    pub address: String,
    #[serde(default)]
    pub service: Option<String>,
    pub pin: [u8; 32],
    pub token: String,
    pub usb: bool,
}

impl Peer {
    pub fn id(&self) -> String {
        hex::encode(Sha256::digest(self.pin))
    }
}

pub struct AuthInfo {
    pub token: Option<String>,
    pub name: Option<String>,
    pub service: Option<String>,
    pub app_version: Option<String>,
    pub protocol_version: Option<u32>,
}

#[derive(Debug)]
struct PinnedCertificate {
    pin: [u8; 32],
    crypto: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinnedCertificate {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let actual = Sha256::digest(certificate.as_ref());
        if bool::from(self.pin.as_slice().ct_eq(actual.as_slice())) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "The phone identity does not match the pairing code".into(),
            ))
        }
    }
    fn verify_tls12_signature(
        &self,
        data: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            data,
            cert,
            signature,
            &self.crypto.signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        data: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            data,
            cert,
            signature,
            &self.crypto.signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.crypto
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub fn pairing_code(code: &str) -> Result<([u8; 32], String)> {
    let cleaned: String = code
        .trim()
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let bytes = URL_SAFE_NO_PAD
        .decode(cleaned)
        .context("Enter the complete pairing code from the phone")?;
    ensure!(bytes.len() == 48, "The pairing code is incomplete");
    Ok((
        bytes[..32].try_into()?,
        URL_SAFE_NO_PAD.encode(&bytes[32..]),
    ))
}

pub fn parse_address(address: &str) -> Result<SocketAddr> {
    if let Ok(ip) = address.trim().parse::<std::net::Ipv4Addr>() {
        return Ok((ip, PORT).into());
    }
    let endpoint: SocketAddr = address
        .trim()
        .parse()
        .context("Enter the IPv4 address shown on the phone")?;
    ensure!(
        endpoint.is_ipv4() && endpoint.port() != 0,
        "Enter the phone's IPv4 address and port"
    );
    Ok(endpoint)
}

#[cfg(test)]
pub async fn connect(
    endpoint: SocketAddr,
    bind: Option<SocketAddr>,
    pin: [u8; 32],
) -> Result<TlsStream<TcpStream>> {
    connect_within(endpoint, bind, pin, Duration::from_secs(4)).await
}

pub async fn connect_within(
    endpoint: SocketAddr,
    bind: Option<SocketAddr>,
    pin: [u8; 32],
    tcp_timeout: Duration,
) -> Result<TlsStream<TcpStream>> {
    let socket = TcpSocket::new_v4()?;
    if let Some(local) = bind {
        socket.bind(local)?;
    }
    let tcp = timeout(tcp_timeout, socket.connect(endpoint))
        .await
        .context("The phone did not answer")??;
    tcp.set_nodelay(true)?;
    let crypto = Arc::new(ring::default_provider());
    let verifier = PinnedCertificate {
        pin,
        crypto: crypto.clone(),
    };
    let config = ClientConfig::builder_with_provider(crypto)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(timeout(
        Duration::from_secs(5),
        TlsConnector::from(Arc::new(config)).connect(ServerName::try_from("voxtether.local")?, tcp),
    )
    .await
    .context("The secure handshake timed out")??)
}

pub enum Frame<'a> {
    Control(Value),
    Audio {
        first: u64,
        phone_time_ns: u64,
        pcm: &'a [u8],
    },
}

pub async fn read_frame<'a>(
    input: &mut (impl AsyncRead + Unpin),
    buffer: &'a mut Vec<u8>,
) -> Result<Frame<'a>> {
    let kind = input.read_u8().await?;
    let length = input.read_u32().await? as usize;
    match kind {
        1 if (1..=4096).contains(&length) => {
            buffer.resize(length, 0);
            input.read_exact(buffer).await?;
            let message: Value = serde_json::from_slice(buffer)?;
            if let Some(error) = message.get("error").and_then(Value::as_str) {
                bail!("{error}");
            }
            Ok(Frame::Control(message))
        }
        2 if (17..=131072).contains(&length) => {
            let first = input.read_u64().await?;
            let phone_time_ns = input.read_u64().await?;
            buffer.resize(length - 16, 0);
            input.read_exact(buffer).await?;
            Ok(Frame::Audio {
                first,
                phone_time_ns,
                pcm: buffer,
            })
        }
        _ => bail!("Unexpected frame type or length"),
    }
}

pub async fn control(output: &mut (impl AsyncWrite + Unpin), message: Value) -> Result<()> {
    let bytes = serde_json::to_vec(&message)?;
    ensure!(bytes.len() <= 4096, "Control message is too large");
    output.write_u8(1).await?;
    output.write_u32(bytes.len() as u32).await?;
    output.write_all(&bytes).await?;
    output.flush().await?;
    Ok(())
}

pub async fn authenticate(
    stream: &mut TlsStream<TcpStream>,
    id: &str,
    name: &str,
    proof: &str,
    pair: bool,
) -> Result<AuthInfo> {
    control(
        stream,
        json!({
            "version": 1,
            "protocol_version": PROTOCOL_VERSION,
            "app_version": crate::updater::APP_VERSION,
            "id": id,
            "name": name,
            "proof": proof,
            "pair": pair
        }),
    )
    .await?;
    let mut buffer = Vec::new();
    let response = timeout(
        Duration::from_secs(if pair { 35 } else { 5 }),
        read_frame(stream, &mut buffer),
    )
    .await
    .context("The phone did not confirm the connection")??;
    if let Frame::Control(response) = response {
        let peer_name = response
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.chars().take(80).collect());
        let peer_service = response
            .get("service")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.chars().take(120).collect());
        let peer_version = response
            .get("app_version")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.chars().take(32).collect());
        let peer_protocol_version = response
            .get("protocol_version")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|&value| value > 0);
        if pair {
            let token = response
                .get("token")
                .and_then(Value::as_str)
                .context("The phone refused pairing")?;
            ensure!(
                URL_SAFE_NO_PAD.decode(token)?.len() == 32,
                "Invalid phone credential"
            );
            return Ok(AuthInfo {
                token: Some(token.to_owned()),
                name: peer_name,
                service: peer_service,
                app_version: peer_version,
                protocol_version: peer_protocol_version,
            });
        }
        if response.get("accepted").and_then(Value::as_bool) == Some(true) {
            return Ok(AuthInfo {
                token: None,
                name: peer_name,
                service: peer_service,
                app_version: peer_version,
                protocol_version: peer_protocol_version,
            });
        }
    }
    bail!("The phone refused the connection")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};
    use tokio::{io::AsyncWriteExt, net::TcpListener};
    use tokio_rustls::TlsAcceptor;

    #[tokio::test]
    async fn frame_buffer_reuses_storage_across_payload_sizes() -> Result<()> {
        let mut wire = Vec::new();
        for payload in [b"abcdef".as_slice(), b"xy"] {
            wire.write_u8(2).await?;
            wire.write_u32(16 + payload.len() as u32).await?;
            wire.write_u64(0).await?;
            wire.write_u64(200).await?;
            wire.write_all(payload).await?;
        }
        let mut input = wire.as_slice();
        let mut buffer = Vec::with_capacity(6);
        let storage = buffer.as_ptr();
        for expected in [b"abcdef".as_slice(), b"xy"] {
            let Frame::Audio { pcm, .. } = read_frame(&mut input, &mut buffer).await? else {
                panic!("expected audio")
            };
            assert_eq!(pcm.as_ptr(), storage);
            assert_eq!(pcm, expected);
        }
        Ok(())
    }

    #[tokio::test]
    async fn tls_pin_and_pcm_are_bit_exact() -> Result<()> {
        let certificate = rcgen::generate_simple_self_signed(vec!["voxtether.local".into()])?;
        let pin = Sha256::digest(certificate.cert.der().as_ref()).into();
        let server = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate.cert.der().clone()],
                PrivatePkcs8KeyDer::from(certificate.signing_key.serialize_der()).into(),
            )?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let original: Vec<u8> = (0..3201).map(|i| (i * 71) as u8).collect();
        let expected = original.clone();
        let task = tokio::spawn(async move {
            let acceptor = TlsAcceptor::from(Arc::new(server));
            let (wrong, _) = listener.accept().await?;
            assert!(acceptor.accept(wrong).await.is_err());
            let (good, _) = listener.accept().await?;
            let mut tls = acceptor.accept(good).await?;
            tls.write_u8(2).await?;
            tls.write_u32((original.len() + 16) as u32).await?;
            tls.write_u64(0).await?;
            tls.write_u64(200).await?;
            tls.write_all(&original).await?;
            tls.flush().await?;
            Ok::<_, anyhow::Error>(())
        });
        assert!(connect(address, None, [0; 32]).await.is_err());
        let mut tls = connect(address, None, pin).await?;
        let mut buffer = Vec::new();
        let Frame::Audio { pcm, .. } = read_frame(&mut tls, &mut buffer).await? else {
            panic!("expected audio")
        };
        assert_eq!(expected, pcm);
        task.await??;
        Ok(())
    }

    #[test]
    fn peer_deserializes_legacy_json_and_hashes_pin() -> Result<()> {
        let legacy = json!({
            "name": "Pixel 8",
            "address": "192.168.1.24:41873",
            "pin": vec![5u8; 32],
            "token": "tok",
            "usb": false
        });
        let peer: Peer = serde_json::from_value(legacy)?;
        assert_eq!(peer.service, None);
        assert_eq!(peer.id().len(), 64);
        assert_eq!(peer.id(), hex::encode(Sha256::digest([5u8; 32])));
        Ok(())
    }
}
