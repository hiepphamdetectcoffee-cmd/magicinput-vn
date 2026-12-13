//! Cấu hình lưu trên đĩa (tên máy, máy đã ghép nối, tuỳ chọn).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::crypto::{self, Secret};
use crate::protocol::{Os, Side};
use crate::{DEFAULT_DISCOVERY_PORT, DEFAULT_TCP_PORT};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeerConfig {
    pub id: String,
    pub name: String,
    pub os: Os,
    /// Bí mật ghép nối (hex). Ai có tệp này có thể giả làm máy đã ghép nối.
    pub secret: String,
    /// Địa chỉ gần nhất "ip:cổng".
    pub addr: Option<String>,
    /// Máy kia nằm ở cạnh nào của màn hình máy này.
    pub side: Side,
}

impl PeerConfig {
    pub fn secret_bytes(&self) -> Option<Secret> {
        let v = hex::decode(&self.secret).ok()?;
        v.try_into().ok()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub device_id: String,
    pub device_name: String,
    pub listen_port: u16,
    pub discovery_port: u16,
    pub peer: Option<PeerConfig>,
    /// ⌘ trên Mac thành Ctrl trên Windows/Linux (và ngược lại).
    pub cmd_as_ctrl: bool,
    pub sync_clipboard: bool,
    /// Số lần "đẩy" vào mép màn hình trước khi chuyển sang máy kia.
    pub edge_resistance: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            device_id: hex::encode(crypto::random_bytes::<8>()),
            device_name: default_device_name(),
            listen_port: DEFAULT_TCP_PORT,
            discovery_port: DEFAULT_DISCOVERY_PORT,
            peer: None,
            cmd_as_ctrl: true,
            sync_clipboard: true,
            edge_resistance: 3,
        }
    }
}

fn default_device_name() -> String {
    let host = gethostname::gethostname().to_string_lossy().trim().to_string();
    if host.is_empty() { format!("Máy {}", Os::current().label()) } else { host }
}

impl Config {
    pub fn default_path() -> PathBuf {
        directories::ProjectDirs::from("vn", "HiepPham", crate::APP_ID)
            .map(|d| d.config_dir().join("config.json"))
            .unwrap_or_else(|| PathBuf::from("magicinput-vn.json"))
    }

    pub fn load_or_create(path: &Path) -> Result<Config> {
        if path.exists() {
            let text = std::fs::read_to_string(path).with_context(|| format!("không đọc được {}", path.display()))?;
            let cfg: Config =
                serde_json::from_str(&text).with_context(|| format!("tệp cấu hình hỏng: {}", path.display()))?;
            Ok(cfg)
        } else {
            let cfg = Config::default();
            cfg.save(path)?;
            Ok(cfg)
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        let text = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("json.tmp");
        let _ = std::fs::remove_file(&tmp);
        write_private(&tmp, text.as_bytes()).with_context(|| format!("không ghi được {}", tmp.display()))?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn peer_secret(&self) -> Option<(String, Secret)> {
        let p = self.peer.as_ref()?;
        Some((p.id.clone(), p.secret_bytes()?))
    }
}

/// Tạo tệp mới chỉ chủ sở hữu đọc được ngay từ đầu (tệp chứa bí mật ghép nối).
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(data)?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_and_load() {
        let dir = std::env::temp_dir().join(format!("mivn-test-{}", hex::encode(crypto::random_bytes::<4>())));
        let path = dir.join("config.json");
        let mut cfg = Config::load_or_create(&path).unwrap();
        assert_eq!(cfg.device_id.len(), 16);
        let secret = crypto::random_bytes::<32>();
        cfg.peer = Some(PeerConfig {
            id: "abcd".into(),
            name: "Laptop Hiệp".into(),
            os: Os::Windows,
            secret: hex::encode(secret),
            addr: Some("192.168.1.20:47820".into()),
            side: Side::Left,
        });
        cfg.save(&path).unwrap();
        let back = Config::load_or_create(&path).unwrap();
        assert_eq!(back, cfg);
        assert_eq!(back.peer_secret().unwrap().1, secret);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn missing_fields_use_defaults() {
        let cfg: Config = serde_json::from_str(r#"{"device_id":"x","device_name":"y"}"#).unwrap();
        assert_eq!(cfg.listen_port, DEFAULT_TCP_PORT);
        assert!(cfg.cmd_as_ctrl);
        assert_eq!(cfg.edge_resistance, 3);
    }
}
