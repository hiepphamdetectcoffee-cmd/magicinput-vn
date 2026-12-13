//! Đồng bộ văn bản clipboard khi con trỏ đổi máy.

use std::sync::Mutex;

use crate::protocol::MAX_CLIPBOARD_BYTES;

pub trait ClipboardIo: Send + Sync {
    fn get_text(&self) -> Option<String>;
    fn set_text(&self, text: &str);
}

/// Clipboard của hệ điều hành.
pub struct SystemClipboard(Mutex<Option<arboard::Clipboard>>);

impl SystemClipboard {
    pub fn new() -> Self {
        Self(Mutex::new(None))
    }

    fn with<R>(&self, f: impl FnOnce(&mut arboard::Clipboard) -> Option<R>) -> Option<R> {
        let mut guard = self.0.lock().ok()?;
        if guard.is_none() {
            *guard = arboard::Clipboard::new().map_err(|e| tracing::warn!("không mở được clipboard: {e}")).ok();
        }
        f(guard.as_mut()?)
    }
}

impl Default for SystemClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardIo for SystemClipboard {
    fn get_text(&self) -> Option<String> {
        self.with(|c| c.get_text().ok())
    }

    fn set_text(&self, text: &str) {
        self.with(|c| c.set_text(text.to_owned()).map_err(|e| tracing::warn!("ghi clipboard lỗi: {e}")).ok());
    }
}

/// Clipboard trong bộ nhớ (dùng cho kiểm thử).
#[derive(Default)]
pub struct MemoryClipboard(pub Mutex<Option<String>>);

impl ClipboardIo for MemoryClipboard {
    fn get_text(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }

    fn set_text(&self, text: &str) {
        *self.0.lock().unwrap() = Some(text.to_owned());
    }
}

/// Chỉ gửi khi nội dung đã đổi kể từ lần đồng bộ trước.
#[derive(Debug, Default)]
pub struct ClipboardSync {
    last: Option<String>,
}

impl ClipboardSync {
    pub fn outgoing(&mut self, current: Option<String>) -> Option<String> {
        let text = current?;
        if text.is_empty() || text.len() > MAX_CLIPBOARD_BYTES || self.last.as_ref() == Some(&text) {
            return None;
        }
        self.last = Some(text.clone());
        Some(text)
    }

    pub fn incoming(&mut self, text: &str) {
        self.last = Some(text.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_text_is_sent() {
        let mut s = ClipboardSync::default();
        assert_eq!(s.outgoing(None), None);
        assert_eq!(s.outgoing(Some("chào".into())).as_deref(), Some("chào"));
        assert_eq!(s.outgoing(Some("chào".into())), None);
        s.incoming("từ máy kia");
        assert_eq!(s.outgoing(Some("từ máy kia".into())), None, "không gửi ngược lại");
        assert_eq!(s.outgoing(Some(String::new())), None);
        assert_eq!(s.outgoing(Some("x".repeat(MAX_CLIPBOARD_BYTES + 1))), None);
    }
}
