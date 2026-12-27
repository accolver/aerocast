use super::*;

#[derive(Clone, Copy)]
pub struct ClipboardLimits {
    pub items: usize,
    pub bytes: usize,
    pub ttl: i64,
}

impl Store {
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
