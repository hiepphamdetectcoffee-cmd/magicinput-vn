//! Chuyển đổi phím giữa các hệ điều hành và phím tắt thu hồi con trỏ.

use std::collections::HashSet;

use rdev::{Button, Key};

use crate::protocol::Os;

/// Đổi phím khi gửi từ `from` sang `to`.
/// Trả về `None` nếu phím không thể chuyển (mã phím thô khác hệ điều hành).
pub fn translate(key: Key, from: Os, to: Os, cmd_as_ctrl: bool) -> Option<Key> {
    if from == to {
        return Some(key);
    }
    if matches!(key, Key::Unknown(_)) {
        return None;
    }
    let mac_involved = from == Os::MacOs || to == Os::MacOs;
    if cmd_as_ctrl && mac_involved {
        // ⌘ ↔ Ctrl để Cmd+C trên Mac thành Ctrl+C trên Windows và ngược lại.
        return Some(match key {
            Key::MetaLeft => Key::ControlLeft,
            Key::MetaRight => Key::ControlRight,
            Key::ControlLeft => Key::MetaLeft,
            Key::ControlRight => Key::MetaRight,
            k => k,
        });
    }
    Some(key)
}

/// Theo dõi Ctrl/Alt để nhận phím tắt Ctrl + Alt + Esc (Mac: Control + Option + Esc).
#[derive(Debug, Default, Clone)]
pub struct HotkeyTracker {
    ctrl: HashSet<Key>,
    alt: HashSet<Key>,
}

impl HotkeyTracker {
    /// Cập nhật trạng thái; trả về `true` khi vừa nhấn tổ hợp thu hồi.
    pub fn update(&mut self, key: Key, down: bool) -> bool {
        match key {
            Key::ControlLeft | Key::ControlRight => {
                if down {
                    self.ctrl.insert(key);
                } else {
                    self.ctrl.remove(&key);
                }
                false
            }
            Key::Alt | Key::AltGr => {
                if down {
                    self.alt.insert(key);
                } else {
                    self.alt.remove(&key);
                }
                false
            }
            Key::Escape => down && !self.ctrl.is_empty() && !self.alt.is_empty(),
            _ => false,
        }
    }

    pub fn reset(&mut self) {
        self.ctrl.clear();
        self.alt.clear();
    }
}

/// Các phím/nút đang được giữ, để nhả hết khi đổi máy.
#[derive(Debug, Default, Clone)]
pub struct Pressed {
    pub keys: HashSet<Key>,
    pub buttons: HashSet<Button>,
}

impl Pressed {
    pub fn key(&mut self, key: Key, down: bool) {
        if down {
            self.keys.insert(key);
        } else {
            self.keys.remove(&key);
        }
    }

    pub fn button(&mut self, b: Button, down: bool) {
        if down {
            self.buttons.insert(b);
        } else {
            self.buttons.remove(&b);
        }
    }

    pub fn take(&mut self) -> (Vec<Key>, Vec<Button>) {
        (self.keys.drain().collect(), self.buttons.drain().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_to_windows_swaps_cmd_and_ctrl() {
        assert_eq!(translate(Key::MetaLeft, Os::MacOs, Os::Windows, true), Some(Key::ControlLeft));
        assert_eq!(translate(Key::ControlRight, Os::MacOs, Os::Windows, true), Some(Key::MetaRight));
        assert_eq!(translate(Key::KeyC, Os::MacOs, Os::Windows, true), Some(Key::KeyC));
    }

    #[test]
    fn windows_to_mac_swaps_back() {
        assert_eq!(translate(Key::ControlLeft, Os::Windows, Os::MacOs, true), Some(Key::MetaLeft));
        assert_eq!(translate(Key::MetaLeft, Os::Windows, Os::MacOs, true), Some(Key::ControlLeft));
    }

    #[test]
    fn swap_can_be_disabled_and_same_os_untouched() {
        assert_eq!(translate(Key::MetaLeft, Os::MacOs, Os::Windows, false), Some(Key::MetaLeft));
        assert_eq!(translate(Key::MetaLeft, Os::MacOs, Os::MacOs, true), Some(Key::MetaLeft));
        assert_eq!(translate(Key::ControlLeft, Os::Windows, Os::Linux, true), Some(Key::ControlLeft));
    }

    #[test]
    fn unknown_keys_only_same_os() {
        assert_eq!(translate(Key::Unknown(99), Os::MacOs, Os::MacOs, true), Some(Key::Unknown(99)));
        assert_eq!(translate(Key::Unknown(99), Os::MacOs, Os::Windows, true), None);
    }

    #[test]
    fn hotkey_detection() {
        let mut h = HotkeyTracker::default();
        assert!(!h.update(Key::Escape, true));
        assert!(!h.update(Key::ControlLeft, true));
        assert!(!h.update(Key::Escape, true));
        assert!(!h.update(Key::Alt, true));
        assert!(h.update(Key::Escape, true));
        assert!(!h.update(Key::Escape, false));
        h.update(Key::Alt, false);
        assert!(!h.update(Key::Escape, true));
    }

    #[test]
    fn pressed_tracking() {
        let mut p = Pressed::default();
        p.key(Key::ShiftLeft, true);
        p.key(Key::KeyA, true);
        p.key(Key::KeyA, false);
        p.button(Button::Left, true);
        let (k, b) = p.take();
        assert_eq!(k, vec![Key::ShiftLeft]);
        assert_eq!(b, vec![Button::Left]);
        assert!(p.keys.is_empty() && p.buttons.is_empty());
    }
}
