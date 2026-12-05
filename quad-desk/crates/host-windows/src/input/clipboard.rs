//! Bidirectional Windows 11 Clipboard Bridge (`CF_UNICODETEXT`) for QuadDesk.
//!
//! Reads and writes UTF-8 text via Win32 `OpenClipboard` / `GetClipboardData` / `SetClipboardData`
//! with SHA-256 loop suppression so remote updates never echo back to the sender.

use quad_desk_protocol::{sha256, MAX_CLIPBOARD_BYTES};

/// Tracks clipboard sync state and bridges UTF-8 text with the Windows 11 clipboard.
pub struct OsClipboardBridge {
    last_synced_hash: Option<[u8; 32]>,
    next_sequence: u32,
}

impl OsClipboardBridge {
    pub fn new() -> Self {
        let initial_hash = read_os_clipboard_text().map(|t| sha256(t.as_bytes()));
        Self {
            last_synced_hash: initial_hash,
            next_sequence: 1,
        }
    }

    /// Applies clipboard text received from Quest 3 / Android to the Windows 11 clipboard.
    pub fn apply_remote_text(&mut self, text: &str) -> Result<(), String> {
        let bounded = clamp_utf8(text, MAX_CLIPBOARD_BYTES);
        let digest = sha256(bounded.as_bytes());
        if self.last_synced_hash == Some(digest) {
            return Ok(());
        }
        write_os_clipboard_text(bounded)?;
        self.last_synced_hash = Some(digest);
        Ok(())
    }

    /// Polls the Windows 11 clipboard for new local copies to push upstream to the connected client.
    pub fn poll_local_change(&mut self) -> Option<(u32, String)> {
        let current = read_os_clipboard_text()?;
        let bounded = clamp_utf8(&current, MAX_CLIPBOARD_BYTES);
        if bounded.is_empty() {
            return None;
        }
        let digest = sha256(bounded.as_bytes());
        if self.last_synced_hash == Some(digest) {
            return None;
        }
        self.last_synced_hash = Some(digest);
        let seq = self.next_sequence;
        self.next_sequence = self.next_sequence.wrapping_add(1);
        Some((seq, bounded.to_string()))
    }
}

fn clamp_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(windows)]
fn read_os_clipboard_text() -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;

    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
            return None;
        }
        if OpenClipboard(None).is_err() {
            return None;
        }
        let result = (|| {
            let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
            let hglobal = HGLOBAL(handle.0 as *mut core::ffi::c_void);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            // Cap scan at 32k UTF-16 code units (~64 KB)
            while len < 32_768 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = core::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

#[cfg(not(windows))]
fn read_os_clipboard_text() -> Option<String> {
    None
}

#[cfg(windows)]
fn write_os_clipboard_text(text: &str) -> Result<(), String> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    const CF_UNICODETEXT: u32 = 13;

    let mut utf16: Vec<u16> = text.encode_utf16().collect();
    utf16.push(0);
    let byte_len = utf16.len() * core::mem::size_of::<u16>();

    unsafe {
        OpenClipboard(None).map_err(|e| format!("OpenClipboard failed: {e}"))?;
        let write_res = (|| -> Result<(), String> {
            EmptyClipboard().map_err(|e| format!("EmptyClipboard failed: {e}"))?;
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len)
                .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                return Err("GlobalLock returned null".to_string());
            }
            core::ptr::copy_nonoverlapping(utf16.as_ptr(), dst, utf16.len());
            let _ = GlobalUnlock(hmem);
            SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0))
                .map_err(|e| format!("SetClipboardData failed: {e}"))?;
            Ok(())
        })();
        let _ = CloseClipboard();
        write_res
    }
}

#[cfg(not(windows))]
fn write_os_clipboard_text(_text: &str) -> Result<(), String> {
    Ok(())
}
