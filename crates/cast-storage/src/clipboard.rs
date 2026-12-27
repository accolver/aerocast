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
        self.require_keys()?;
        let tx = self.conn.unchecked_transaction()?;
        let id = self.insert_text(text, source, now)?;
        let removed = self.evict(now, limits)?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM clipboard_items WHERE item_uid=?1)",
            [&id[..]],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(StorageError::Quota);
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
