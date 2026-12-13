//! Kết nối TCP: đóng khung dữ liệu, bắt tay ghép nối và bắt tay phiên mã hoá.

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

use crate::crypto::{self, Opener, PairingState, Sealer, Secret};
use crate::protocol::{self, MAX_FRAME, Message, Os, PROTOCOL_VERSION};

const MAGIC: [u8; 4] = *b"MIVN";
const CONFIRM: &[u8] = b"magicinput-vn/confirm";

#[derive(Debug, Clone)]
pub struct LocalIdentity {
    pub device_id: String,
    pub name: String,
    pub os: Os,
    /// Cổng TCP máy này lắng nghe, gửi cho máy kia khi ghép nối để nó gọi lại đúng cổng.
    pub listen_port: u16,
}

#[derive(Debug, Serialize, Deserialize)]
struct ClientHello {
    magic: [u8; 4],
    version: u16,
    device_id: String,
    nonce: [u8; 32],
    kind: ClientKind,
}

#[derive(Debug, Serialize, Deserialize)]
enum ClientKind {
    Pair { spake: Vec<u8> },
    Session,
}

#[derive(Debug, Serialize, Deserialize)]
enum ServerHello {
    Pair { device_id: String, nonce: [u8; 32], spake: Vec<u8> },
    Session { device_id: String, nonce: [u8; 32] },
    Reject(RejectReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RejectReason {
    /// Máy kia chưa bật chế độ ghép nối (chưa tạo mã) hoặc mã đã hết hạn.
    NotPairing,
    /// Máy kia không nhận ra thiết bị này (chưa ghép nối hoặc đã quên).
    UnknownDevice,
    VersionMismatch,
}

impl std::fmt::Display for RejectReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            RejectReason::NotPairing => "máy kia chưa tạo mã ghép nối hoặc mã đã hết hạn",
            RejectReason::UnknownDevice => "máy kia chưa ghép nối với máy này",
            RejectReason::VersionMismatch => "hai máy dùng phiên bản giao thức khác nhau",
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct PairInfo {
    name: String,
    os: Os,
    port: u16,
}

/// Kết quả ghép nối thành công.
#[derive(Debug, Clone)]
pub struct PairOutcome {
    pub peer_id: String,
    pub peer_name: String,
    pub peer_os: Os,
    pub peer_port: u16,
    pub secret: Secret,
}

pub async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, data: &[u8]) -> Result<()> {
    if data.len() > MAX_FRAME {
        bail!("khung quá lớn: {} byte", data.len());
    }
    w.write_all(&(data.len() as u32).to_be_bytes()).await?;
    w.write_all(data).await?;
    w.flush().await?;
    Ok(())
}

pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME + 64 {
        bail!("khung quá lớn: {len} byte");
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await?;
    Ok(buf)
}

async fn send_plain<W: AsyncWrite + Unpin, T: Serialize>(w: &mut W, v: &T) -> Result<()> {
    write_frame(w, &protocol::encode(v)?).await
}

async fn recv_plain<R: AsyncRead + Unpin, T: for<'a> Deserialize<'a>>(r: &mut R) -> Result<T> {
    let buf = read_frame(r).await?;
    protocol::decode(&buf)
}

pub struct SecureWriter {
    w: OwnedWriteHalf,
    sealer: Sealer,
}

impl SecureWriter {
    pub async fn send(&mut self, msg: &Message) -> Result<()> {
        let ct = self.sealer.seal(&protocol::encode(msg)?)?;
        write_frame(&mut self.w, &ct).await
    }
}

pub struct SecureReader {
    r: OwnedReadHalf,
    opener: Opener,
}

impl SecureReader {
    pub async fn recv(&mut self) -> Result<Message> {
        let ct = read_frame(&mut self.r).await?;
        let pt = self.opener.open(&ct)?;
        protocol::decode(&pt)
    }
}

/// Kênh đã mã hoá với một máy đã ghép nối.
pub struct SecureConn {
    pub peer_id: String,
    pub reader: SecureReader,
    pub writer: SecureWriter,
}

async fn confirm_keys(
    r: &mut OwnedReadHalf,
    w: &mut OwnedWriteHalf,
    sealer: &mut Sealer,
    opener: &mut Opener,
) -> Result<()> {
    write_frame(w, &sealer.seal(CONFIRM)?).await?;
    let got = opener.open(&read_frame(r).await?).context("xác nhận khoá thất bại")?;
    if got != CONFIRM {
        bail!("xác nhận khoá thất bại");
    }
    Ok(())
}

/// Máy nhập mã: kết nối tới máy đang hiển thị mã và ghép nối.
pub async fn client_pair(stream: TcpStream, me: &LocalIdentity, code: &str) -> Result<PairOutcome> {
    stream.set_nodelay(true).ok();
    let (mut r, mut w) = stream.into_split();
    let (state, spake) = PairingState::start(code);
    let nonce_c = crypto::random_bytes::<32>();
    send_plain(
        &mut w,
        &ClientHello {
            magic: MAGIC,
            version: PROTOCOL_VERSION,
            device_id: me.device_id.clone(),
            nonce: nonce_c,
            kind: ClientKind::Pair { spake },
        },
    )
    .await?;
    let (peer_id, nonce_s, peer_spake) = match recv_plain::<_, ServerHello>(&mut r).await? {
        ServerHello::Pair { device_id, nonce, spake } => (device_id, nonce, spake),
        ServerHello::Reject(reason) => bail!("{reason}"),
        ServerHello::Session { .. } => bail!("phản hồi không hợp lệ"),
    };
    let key = state.finish(&peer_spake)?;
    let (c2s, s2c) = crypto::derive_session_keys(&key, &nonce_c, &nonce_s);
    let mut sealer = Sealer::new(&c2s);
    let mut opener = Opener::new(&s2c);
    let info = PairInfo { name: me.name.clone(), os: me.os, port: me.listen_port };
    write_frame(&mut w, &sealer.seal(&protocol::encode(&info)?)?).await?;
    let reply = read_frame(&mut r).await.map_err(|_| anyhow!("sai mã ghép nối"))?;
    let peer: PairInfo = protocol::decode(&opener.open(&reply).map_err(|_| anyhow!("sai mã ghép nối"))?)?;
    Ok(PairOutcome {
        peer_id,
        peer_name: peer.name,
        peer_os: peer.os,
        peer_port: peer.port,
        secret: crypto::derive_pairing_secret(&key),
    })
}

/// Máy chủ động kết nối tới máy đã ghép nối.
pub async fn client_session(
    stream: TcpStream,
    me: &LocalIdentity,
    expected_peer: &str,
    secret: &Secret,
) -> Result<SecureConn> {
    stream.set_nodelay(true).ok();
    let (mut r, mut w) = stream.into_split();
    let nonce_c = crypto::random_bytes::<32>();
    send_plain(
        &mut w,
        &ClientHello {
            magic: MAGIC,
            version: PROTOCOL_VERSION,
            device_id: me.device_id.clone(),
            nonce: nonce_c,
            kind: ClientKind::Session,
        },
    )
    .await?;
    let (peer_id, nonce_s) = match recv_plain::<_, ServerHello>(&mut r).await? {
        ServerHello::Session { device_id, nonce } => (device_id, nonce),
        ServerHello::Reject(reason) => bail!("{reason}"),
        ServerHello::Pair { .. } => bail!("phản hồi không hợp lệ"),
    };
    if peer_id != expected_peer {
        bail!("thiết bị ở địa chỉ này không phải máy đã ghép nối");
    }
    let (c2s, s2c) = crypto::derive_session_keys(secret, &nonce_c, &nonce_s);
    let mut sealer = Sealer::new(&c2s);
    let mut opener = Opener::new(&s2c);
    confirm_keys(&mut r, &mut w, &mut sealer, &mut opener).await?;
    Ok(SecureConn { peer_id, reader: SecureReader { r, opener }, writer: SecureWriter { w, sealer } })
}

pub enum Incoming {
    Paired(PairOutcome),
    Session(SecureConn),
}

/// Máy nhận kết nối. `take_code` lấy (và huỷ) mã ghép nối đang chờ;
/// `secret_for` tra bí mật của thiết bị đã ghép nối.
pub async fn accept(
    stream: TcpStream,
    me: &LocalIdentity,
    take_code: impl FnOnce() -> Option<String>,
    secret_for: impl FnOnce(&str) -> Option<Secret>,
) -> Result<Incoming> {
    stream.set_nodelay(true).ok();
    let (mut r, mut w) = stream.into_split();
    let hello: ClientHello = recv_plain(&mut r).await?;
    if hello.magic != MAGIC {
        bail!("không phải MagicInput VN");
    }
    if hello.version != PROTOCOL_VERSION {
        send_plain(&mut w, &ServerHello::Reject(RejectReason::VersionMismatch)).await.ok();
        bail!("{}", RejectReason::VersionMismatch);
    }
    let nonce_s = crypto::random_bytes::<32>();
    match hello.kind {
        ClientKind::Pair { spake } => {
            let Some(code) = take_code() else {
                send_plain(&mut w, &ServerHello::Reject(RejectReason::NotPairing)).await.ok();
                bail!("{}", RejectReason::NotPairing);
            };
            let (state, my_spake) = PairingState::start(&code);
            send_plain(&mut w, &ServerHello::Pair { device_id: me.device_id.clone(), nonce: nonce_s, spake: my_spake })
                .await?;
            let key = state.finish(&spake)?;
            let (c2s, s2c) = crypto::derive_session_keys(&key, &hello.nonce, &nonce_s);
            let mut sealer = Sealer::new(&s2c);
            let mut opener = Opener::new(&c2s);
            let first = read_frame(&mut r).await?;
            let peer: PairInfo = protocol::decode(&opener.open(&first).map_err(|_| anyhow!("sai mã ghép nối"))?)?;
            let info = PairInfo { name: me.name.clone(), os: me.os, port: me.listen_port };
            write_frame(&mut w, &sealer.seal(&protocol::encode(&info)?)?).await?;
            Ok(Incoming::Paired(PairOutcome {
                peer_id: hello.device_id,
                peer_name: peer.name,
                peer_os: peer.os,
                peer_port: peer.port,
                secret: crypto::derive_pairing_secret(&key),
            }))
        }
        ClientKind::Session => {
            let Some(secret) = secret_for(&hello.device_id) else {
                send_plain(&mut w, &ServerHello::Reject(RejectReason::UnknownDevice)).await.ok();
                bail!("{}", RejectReason::UnknownDevice);
            };
            send_plain(&mut w, &ServerHello::Session { device_id: me.device_id.clone(), nonce: nonce_s }).await?;
            let (c2s, s2c) = crypto::derive_session_keys(&secret, &hello.nonce, &nonce_s);
            let mut sealer = Sealer::new(&s2c);
            let mut opener = Opener::new(&c2s);
            confirm_keys(&mut r, &mut w, &mut sealer, &mut opener).await?;
            Ok(Incoming::Session(SecureConn {
                peer_id: hello.device_id,
                reader: SecureReader { r, opener },
                writer: SecureWriter { w, sealer },
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    fn ident(id: &str, name: &str, os: Os) -> LocalIdentity {
        LocalIdentity { device_id: id.into(), name: name.into(), os, listen_port: 47820 }
    }

    async fn listener() -> (TcpListener, std::net::SocketAddr) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let a = l.local_addr().unwrap();
        (l, a)
    }

    #[tokio::test]
    async fn pair_then_session() {
        let (l, addr) = listener().await;
        let server = ident("bbbb", "Máy Windows", Os::Windows);
        let client = ident("aaaa", "MacBook của Hiệp", Os::MacOs);

        let srv = tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            let paired = match accept(s, &server, || Some("135790".into()), |_| None).await.unwrap() {
                Incoming::Paired(p) => p,
                Incoming::Session(_) => panic!("cần ghép nối"),
            };
            let (s, _) = l.accept().await.unwrap();
            let secret = paired.secret;
            let conn = match accept(s, &server, || None, |id| (id == "aaaa").then_some(secret)).await.unwrap() {
                Incoming::Session(c) => c,
                Incoming::Paired(_) => panic!("cần phiên"),
            };
            (paired, conn)
        });

        let out = client_pair(TcpStream::connect(addr).await.unwrap(), &client, "135790").await.unwrap();
        assert_eq!(out.peer_id, "bbbb");
        assert_eq!(out.peer_name, "Máy Windows");
        assert_eq!(out.peer_os, Os::Windows);

        let mut conn =
            client_session(TcpStream::connect(addr).await.unwrap(), &client, "bbbb", &out.secret).await.unwrap();
        let (paired, mut sconn) = srv.await.unwrap();
        assert_eq!(paired.secret, out.secret);
        assert_eq!(paired.peer_name, "MacBook của Hiệp");
        assert_eq!(sconn.peer_id, "aaaa");

        conn.writer.send(&Message::Clipboard { text: "Chào bạn".into() }).await.unwrap();
        assert_eq!(sconn.reader.recv().await.unwrap(), Message::Clipboard { text: "Chào bạn".into() });
        sconn.writer.send(&Message::Pong).await.unwrap();
        assert_eq!(conn.reader.recv().await.unwrap(), Message::Pong);
    }

    #[tokio::test]
    async fn wrong_code_fails_both_sides() {
        let (l, addr) = listener().await;
        let server = ident("bbbb", "B", Os::Windows);
        let client = ident("aaaa", "A", Os::MacOs);
        let srv = tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            accept(s, &server, || Some("111111".into()), |_| None).await.err()
        });
        let res = client_pair(TcpStream::connect(addr).await.unwrap(), &client, "222222").await;
        assert!(res.is_err());
        assert!(srv.await.unwrap().is_some());
    }

    #[tokio::test]
    async fn not_pairing_is_rejected() {
        let (l, addr) = listener().await;
        let server = ident("bbbb", "B", Os::Windows);
        let client = ident("aaaa", "A", Os::MacOs);
        tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            let _ = accept(s, &server, || None, |_| None).await;
        });
        let err = client_pair(TcpStream::connect(addr).await.unwrap(), &client, "222222").await.unwrap_err();
        assert!(err.to_string().contains("chưa tạo mã"), "{err}");
    }

    #[tokio::test]
    async fn session_with_wrong_secret_fails() {
        let (l, addr) = listener().await;
        let server = ident("bbbb", "B", Os::Windows);
        let client = ident("aaaa", "A", Os::MacOs);
        let good = crypto::random_bytes::<32>();
        let bad = crypto::random_bytes::<32>();
        let srv = tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            accept(s, &server, || None, |_| Some(good)).await.is_err()
        });
        let res = client_session(TcpStream::connect(addr).await.unwrap(), &client, "bbbb", &bad).await;
        assert!(res.is_err());
        assert!(srv.await.unwrap());
    }

    #[tokio::test]
    async fn unknown_device_rejected() {
        let (l, addr) = listener().await;
        let server = ident("bbbb", "B", Os::Windows);
        let client = ident("aaaa", "A", Os::MacOs);
        tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            let _ = accept(s, &server, || None, |_| None).await;
        });
        let err =
            client_session(TcpStream::connect(addr).await.unwrap(), &client, "bbbb", &[0; 32]).await.err().unwrap();
        assert!(err.to_string().contains("chưa ghép nối"), "{err}");
    }
}
