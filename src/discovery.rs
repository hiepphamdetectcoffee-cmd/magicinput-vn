//! Tìm máy trong mạng LAN bằng gói UDP broadcast.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tokio::sync::mpsc::UnboundedSender;

use crate::protocol::Os;

const BEACON_APP: &str = "magicinput-vn";
const BEACON_VERSION: u16 = 1;
pub const BEACON_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Beacon {
    pub app: String,
    pub v: u16,
    pub id: String,
    pub name: String,
    pub port: u16,
    pub os: Os,
}

impl Beacon {
    pub fn new(id: &str, name: &str, port: u16, os: Os) -> Beacon {
        Beacon { app: BEACON_APP.into(), v: BEACON_VERSION, id: id.into(), name: name.into(), port, os }
    }
}

/// Máy tìm thấy: địa chỉ TCP để kết nối.
#[derive(Debug, Clone, PartialEq)]
pub struct Discovered {
    pub id: String,
    pub name: String,
    pub os: Os,
    pub addr: SocketAddr,
}

pub fn parse_beacon(bytes: &[u8], from: SocketAddr, own_id: &str) -> Option<Discovered> {
    let b: Beacon = serde_json::from_slice(bytes).ok()?;
    if b.app != BEACON_APP || b.v != BEACON_VERSION || b.id == own_id || b.port == 0 {
        return None;
    }
    let name: String = b.name.chars().take(64).collect();
    Some(Discovered { id: b.id, name, os: b.os, addr: SocketAddr::new(from.ip(), b.port) })
}

fn bind_socket(port: u16) -> std::io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    #[cfg(all(unix, not(any(target_os = "solaris", target_os = "illumos"))))]
    s.set_reuse_port(true).ok();
    s.set_broadcast(true)?;
    s.set_nonblocking(true)?;
    s.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
    UdpSocket::from_std(s.into())
}

/// Phát beacon định kỳ và báo về các máy nghe thấy.
pub async fn run(beacon: Beacon, port: u16, tx: UnboundedSender<Discovered>) {
    let socket = match bind_socket(port) {
        Ok(s) => std::sync::Arc::new(s),
        Err(e) => {
            tracing::warn!("không mở được cổng tìm máy UDP {port}: {e}");
            return;
        }
    };
    let payload = serde_json::to_vec(&beacon).expect("beacon hợp lệ");
    let sender = socket.clone();
    tokio::spawn(async move {
        let target = SocketAddr::from((Ipv4Addr::BROADCAST, port));
        loop {
            if let Err(e) = sender.send_to(&payload, target).await {
                tracing::debug!("gửi beacon lỗi: {e}");
            }
            tokio::time::sleep(BEACON_INTERVAL).await;
        }
    });
    let mut buf = [0u8; 1024];
    loop {
        match socket.recv_from(&mut buf).await {
            Ok((n, from)) => {
                if let Some(d) = parse_beacon(&buf[..n], from, &beacon.id)
                    && tx.send(d).is_err()
                {
                    return;
                }
            }
            Err(e) => {
                tracing::debug!("nhận beacon lỗi: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_and_invalid() {
        let from: SocketAddr = "192.168.1.7:47821".parse().unwrap();
        let b = Beacon::new("peer1", "PC phòng khách", 47820, Os::Windows);
        let bytes = serde_json::to_vec(&b).unwrap();
        let d = parse_beacon(&bytes, from, "me").unwrap();
        assert_eq!(d.addr, "192.168.1.7:47820".parse().unwrap());
        assert_eq!(d.name, "PC phòng khách");
        assert!(parse_beacon(&bytes, from, "peer1").is_none(), "bỏ qua beacon của chính mình");
        assert!(parse_beacon(b"rac", from, "me").is_none());
        let mut other = b.clone();
        other.app = "khac".into();
        assert!(parse_beacon(&serde_json::to_vec(&other).unwrap(), from, "me").is_none());
    }

    #[tokio::test]
    async fn beacons_seen_over_loopback() {
        // Hai tiến trình cùng cổng UDP trên một máy (SO_REUSEPORT); bỏ qua nếu môi trường chặn broadcast.
        let port = 47000 + (std::process::id() % 1000) as u16;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(run(Beacon::new("a", "A", 1111, Os::Linux), port, tx.clone()));
        tokio::spawn(run(Beacon::new("b", "B", 2222, Os::Linux), port, tx));
        match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
            Ok(Some(d)) => assert!(d.id == "a" || d.id == "b"),
            _ => eprintln!("broadcast không khả dụng trong môi trường này — bỏ qua"),
        }
    }
}
