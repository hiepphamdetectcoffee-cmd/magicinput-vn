//! Các thông điệp trao đổi giữa hai máy sau khi đã thiết lập kênh mã hoá.

use rdev::{Button, Key};
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u16 = 1;
/// Giới hạn kích thước một khung dữ liệu (bao gồm clipboard).
pub const MAX_FRAME: usize = 1024 * 1024;
/// Giới hạn văn bản clipboard được gửi đi.
pub const MAX_CLIPBOARD_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Hash)]
pub enum Os {
    MacOs,
    Windows,
    #[default]
    Linux,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(target_os = "macos") {
            Os::MacOs
        } else if cfg!(target_os = "windows") {
            Os::Windows
        } else {
            Os::Linux
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Os::MacOs => "macOS",
            Os::Windows => "Windows",
            Os::Linux => "Linux",
        }
    }
}

/// Cạnh màn hình.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Hash)]
pub enum Side {
    Left,
    #[default]
    Right,
}

impl Side {
    pub fn opposite(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

/// Thông điệp sau khi bắt tay thành công.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Message {
    /// Gửi ngay sau khi kết nối: tên, hệ điều hành, kích thước màn hình.
    Hello {
        name: String,
        os: Os,
        screen: (u32, u32),
        version: String,
    },
    /// Máy điều khiển đưa con trỏ sang. `entry` là cạnh của máy nhận mà con trỏ đi vào.
    Enter {
        entry: Side,
        y_ratio: f32,
    },
    MouseDelta {
        dx: i32,
        dy: i32,
    },
    MouseButton {
        button: Button,
        down: bool,
    },
    /// Cuộn, tính bằng pixel.
    Wheel {
        dx: i64,
        dy: i64,
    },
    Key {
        key: Key,
        down: bool,
    },
    /// Máy nhận trả quyền điều khiển (con trỏ đi qua cạnh quay về).
    Leave {
        y_ratio: f32,
    },
    /// Máy điều khiển thu hồi quyền (phím tắt hoặc mất kết nối): nhả mọi phím đang giữ.
    ReleaseAll,
    Clipboard {
        text: String,
    },
    /// Người gửi đặt máy nhận ở cạnh `peer_side` của mình.
    Layout {
        peer_side: Side,
    },
    Ping,
    Pong,
}

pub fn encode<T: Serialize>(value: &T) -> anyhow::Result<Vec<u8>> {
    Ok(postcard::to_stdvec(value)?)
}

pub fn decode<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> anyhow::Result<T> {
    Ok(postcard::from_bytes(bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_all_messages() {
        let msgs = vec![
            Message::Hello {
                name: "Máy của Hiệp".into(),
                os: Os::MacOs,
                screen: (2560, 1600),
                version: "0.1.0".into(),
            },
            Message::Enter { entry: Side::Left, y_ratio: 0.25 },
            Message::MouseDelta { dx: -12, dy: 7 },
            Message::MouseButton { button: Button::Left, down: true },
            Message::Wheel { dx: 0, dy: -3 },
            Message::Key { key: Key::KeyA, down: true },
            Message::Key { key: Key::Unknown(42), down: false },
            Message::Leave { y_ratio: 0.9 },
            Message::ReleaseAll,
            Message::Clipboard { text: "Xin chào, tiếng Việt có dấu: ắ ầ ữ ợ".into() },
            Message::Layout { peer_side: Side::Left },
            Message::Ping,
            Message::Pong,
        ];
        for m in msgs {
            let bytes = encode(&m).unwrap();
            let back: Message = decode(&bytes).unwrap();
            assert_eq!(m, back);
        }
    }

    #[test]
    fn side_opposite() {
        assert_eq!(Side::Left.opposite(), Side::Right);
        assert_eq!(Side::Right.opposite(), Side::Left);
    }
}
