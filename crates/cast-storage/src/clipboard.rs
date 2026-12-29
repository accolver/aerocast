use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardItemKind {
    Text = 0,
    Image = 1,
    Link = 2,
    Color = 3,
    File = 4,
}

impl ClipboardItemKind {
    pub fn from_i32(value: i32) -> Self {
        match value {
            1 => Self::Image,
            2 => Self::Link,
            3 => Self::Color,
            4 => Self::File,
            _ => Self::Text,
        }
    }
}

impl Zeroize for ClipboardItemKind {
    fn zeroize(&mut self) {
        *self = Self::Text;
    }
}

/// Classifies captured clipboard text into a structured `ClipboardItemKind`.
pub fn classify_clipboard_text(text: &str) -> ClipboardItemKind {
    if text.starts_with("\0PNG ") {
        return ClipboardItemKind::Image;
    }
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed.contains('\n')
        || trimmed.contains('\r')
        || trimmed.contains('\0')
    {
        return ClipboardItemKind::Text;
    }
    if is_color_string(trimmed) {
        return ClipboardItemKind::Color;
    }
    if is_http_url(trimmed) {
        return ClipboardItemKind::Link;
    }
    if is_absolute_file_path(trimmed) {
        return ClipboardItemKind::File;
    }
    ClipboardItemKind::Text
}

fn is_color_string(s: &str) -> bool {
    if let Some(hex) = s.strip_prefix('#') {
        return matches!(hex.len(), 3 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let lower = s.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return is_valid_rgb_args(inner);
    }
    if let Some(inner) = lower
        .strip_prefix("hsl(")
        .or_else(|| lower.strip_prefix("hsla("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return is_valid_hsl_args(inner);
    }
    false
}

fn split_color_args(inner: &str) -> Option<(Vec<&str>, Option<&str>)> {
    let inner = inner.trim();
    if inner.is_empty() || inner.contains('(') || inner.contains(')') {
        return None;
    }
    if inner.contains(',') {
        if inner.contains('/') {
            return None;
        }
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        match parts.len() {
            3 => Some((parts, None)),
            4 => Some((parts[..3].to_vec(), Some(parts[3]))),
            _ => None,
        }
    } else if let Some((channels, alpha)) = inner.split_once('/') {
        if alpha.contains('/') {
            return None;
        }
        let parts: Vec<&str> = channels.split_whitespace().collect();
        let alpha = alpha.trim();
        if parts.len() == 3 && !alpha.is_empty() {
            Some((parts, Some(alpha)))
        } else {
            None
        }
    } else {
        let parts: Vec<&str> = inner.split_whitespace().collect();
        if parts.len() == 3 {
            Some((parts, None))
        } else {
            None
        }
    }
}

fn is_valid_percent(tok: &str) -> bool {
    tok.strip_suffix('%')
        .and_then(|n| n.parse::<f64>().ok())
        .is_some_and(|v| v.is_finite() && (0.0..=100.0).contains(&v))
}

fn is_valid_alpha(tok: &str) -> bool {
    is_valid_percent(tok)
        || tok
            .parse::<f64>()
            .ok()
            .is_some_and(|v| v.is_finite() && (0.0..=1.0).contains(&v))
}

fn is_valid_rgb_channel(tok: &str) -> bool {
    is_valid_percent(tok)
        || tok
            .parse::<f64>()
            .ok()
            .is_some_and(|v| v.is_finite() && (0.0..=255.0).contains(&v))
}

fn is_valid_rgb_args(inner: &str) -> bool {
    let Some((channels, alpha)) = split_color_args(inner) else {
        return false;
    };
    channels.iter().all(|c| is_valid_rgb_channel(c)) && alpha.is_none_or(is_valid_alpha)
}

fn is_valid_hue(tok: &str) -> bool {
    let num = tok
        .strip_suffix("deg")
        .or_else(|| tok.strip_suffix("grad"))
        .or_else(|| tok.strip_suffix("rad"))
        .or_else(|| tok.strip_suffix("turn"))
        .unwrap_or(tok);
    num.parse::<f64>().ok().is_some_and(f64::is_finite)
}

fn is_valid_hsl_args(inner: &str) -> bool {
    let Some((channels, alpha)) = split_color_args(inner) else {
        return false;
    };
    is_valid_hue(channels[0])
        && is_valid_percent(channels[1])
        && is_valid_percent(channels[2])
        && alpha.is_none_or(is_valid_alpha)
}

fn is_http_url(s: &str) -> bool {
    if s.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((scheme, rest)) = s.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !authority.is_empty()
}

fn is_absolute_file_path(s: &str) -> bool {
    if s.starts_with('/') && !s.starts_with("//") && s.len() > 1 {
        return true;
    }
    if s.starts_with("~/") && s.len() > 2 {
        return true;
    }
    let bytes = s.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

#[derive(Clone, Copy)]
pub struct ClipboardLimits {
    pub items: usize,
    pub bytes: usize,
    pub ttl: i64,
}

impl Store {
    /// Sequential paste follows capture order, independent of pins. Decrypt
    /// only the selected item; no preview list crosses the worker boundary.
    pub fn clipboard_at_offset(
        &self,
        offset: usize,
    ) -> Result<Option<Zeroizing<String>>, StorageError> {
        self.require_keys()?;
        let uid: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT item_uid FROM clipboard_items
             ORDER BY last_used_epoch_secs DESC, rowid DESC
             LIMIT 1 OFFSET (?1 % max(1, (SELECT count(*) FROM clipboard_items)))",
                params![offset as i64],
                |row| row.get(0),
            )
            .optional()?;
        let Some(uid) = uid else { return Ok(None) };
        self.decrypt_clipboard_item(&uid.try_into().map_err(|_| StorageError::Crypto)?)
    }

    /// Evictions and insertion commit together. Never trust the redundant size column.
    pub fn capture(
        &self,
        text: &str,
        source: Option<&str>,
        now: i64,
        limits: ClipboardLimits,
    ) -> Result<[u8; 16], StorageError> {
        self.capture_until(text, source, now, limits, &|| false)
    }

    pub fn capture_until(
        &self,
        text: &str,
        source: Option<&str>,
        now: i64,
        limits: ClipboardLimits,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<[u8; 16], StorageError> {
        self.require_keys()?;
        // Reject oversized fallback items before cloning, serializing or allocating
        // padded buffers. JSON escapes can make a short control-heavy string large.
        if text.len().saturating_add(source.unwrap_or_default().len()) > limits.bytes {
            return Err(StorageError::Quota);
        }
        let escaped = |s: &str| {
            s.bytes()
                .map(|b| match b {
                    b'"' | b'\\' | 8 | 9 | 10 | 12 | 13 => 2usize,
                    0..=31 => 6,
                    _ => 1,
                })
                .sum::<usize>()
        };
        let projected = escaped(text)
            + escaped(source.unwrap_or_default())
            + escaped(&Zeroizing::new(truncate_utf8(
                cast_platform::clipboard::preview(text).unwrap_or(text),
                PREVIEW_MAX_BYTES,
            )))
            + 96;
        if projected > limits.bytes {
            return Err(StorageError::Quota);
        }
        if cancelled() {
            return Err(StorageError::Cancelled);
        }
        let tx = self.conn.unchecked_transaction()?;
        let id = self.insert_text(text, source, now, cancelled)?;
        if cancelled() {
            return Err(StorageError::Cancelled);
        }
        let removed = self.evict(now, limits)?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM clipboard_items WHERE item_uid=?1)",
            [&id[..]],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(StorageError::Quota);
        }
        if cancelled() {
            return Err(StorageError::Cancelled);
        }
        tx.commit()?;
        if removed {
            self.checkpoint_truncate()?;
        }
        Ok(id)
    }

    pub fn prune(&self, now: i64, limits: ClipboardLimits) -> Result<(), StorageError> {
        self.require_keys()?;
        let tx = self.conn.unchecked_transaction()?;
        let removed = self.evict(now, limits)?;
        tx.commit()?;
        if removed {
            self.checkpoint_truncate()?;
        }
        Ok(())
    }

    fn evict(&self, now: i64, limits: ClipboardLimits) -> Result<bool, StorageError> {
        let expired = self.conn.execute(
            "DELETE FROM clipboard_items WHERE pinned=0 AND last_used_epoch_secs<=?1",
            [now.saturating_sub(limits.ttl)],
        )?;
        let excess = self.conn.execute(
            "WITH ranked AS (
                SELECT rowid AS id, pinned,
                    row_number() OVER w AS position,
                    sum(length(ciphertext)) OVER w AS bytes
                FROM clipboard_items
                WINDOW w AS (ORDER BY pinned DESC, last_used_epoch_secs DESC, rowid DESC)
             )
             DELETE FROM clipboard_items WHERE rowid IN (
                SELECT id FROM ranked WHERE pinned=0 AND (position>?1 OR bytes>?2)
             )",
            params![
                limits.items as i64,
                limits.bytes.min(i64::MAX as usize) as i64
            ],
        )?;
        Ok(expired + excess > 0)
    }

    pub fn pin(
        &self,
        id: &[u8; 16],
        pin: bool,
        limits: ClipboardLimits,
    ) -> Result<bool, StorageError> {
        self.require_keys()?;
        let tx = self.conn.unchecked_transaction()?;
        let updated = tx.execute(
            "UPDATE clipboard_items SET pinned=?1 WHERE item_uid=?2",
            params![pin, &id[..]],
        )?;
        if pin {
            let (count,bytes):(usize,usize)=tx.query_row("SELECT count(*),coalesce(sum(length(ciphertext)),0) FROM clipboard_items WHERE pinned=1",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
            if count > limits.items / 2 || bytes > limits.bytes / 4 * 3 {
                return Ok(false);
            }
        }
        tx.commit()?;
        Ok(updated == 1)
    }
}
