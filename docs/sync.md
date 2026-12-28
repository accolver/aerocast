# Settings Sync & Encrypted Backups

`builtin.sync` and `aerocast backup` provide two explicit, user-triggered ways to
back up and synchronize portable AeroCast configuration across machines:

1. **Encrypted Settings Bundles (`.aerocast-backup`)** — single-file, passphrase-encrypted
   export/import via CLI or Launcher Form.
2. **Manual Git Settings Sync** — per-device bare Git repository sync with explicit
   scope selection via `[sync] include`.

No background timer, startup fetch, or automatic upload runs without your explicit action.

---

## Encrypted Settings Bundles (`.aerocast-backup`)

### CLI Usage

```sh
aerocast backup export ~/aerocast-backup.aerocast-backup
aerocast backup import ~/aerocast-backup.aerocast-backup
```

- Passphrase is read from `AEROCAST_BACKUP_PASSPHRASE` if set, or prompted on stdin
  (minimum 8 characters required for export).
- CLI `export` / `import` bundles `~/.aerocast.toml`, `~/.config/aerocast/snippets.toml`,
  workspace `*.json` files, and `favorites` from `store.db`, then triggers a live daemon
  config reload on import.

### Launcher Forms

Search for either command in AeroCast:

- **Export Settings Bundle** (`builtin.sync:export-bundle`) — prompts for the target
  path (default `~/aerocast-backup.aerocast-backup`) and a password-masked passphrase.
- **Import Settings Bundle** (`builtin.sync:import-bundle`) — decrypts the archive,
  validates all configuration, snippet, and workspace payloads before touching disk,
  writes files atomically (`0600`), and reloads AeroCast.

*(Note: Launcher bundle export/import covers `~/.aerocast.toml`, `snippets.toml`, and
workspaces; use `aerocast backup` on the CLI to also include SQLite `favorites`.)*

### Bundle Format & Security (`ACBK\x01`)

- **Authenticated Header (65 bytes, bound as AAD)**: 5-byte magic `ACBK\x01`, 32-byte
  random salt, 4-byte little-endian KDF round count (default `200,000`; accepted range
  `10,000..=5,000,000`), and 24-byte random XChaCha20 nonce.
- **Key Derivation & Encryption**: iterated keyed BLAKE3 KDF (`aerocast/v1/settings-bundle-kdf`)
  into XChaCha20-Poly1305 AEAD over UTF-8 JSON.
- **Limits & Exclusions**: 8 MiB maximum bundle size, symlink refusal (`O_NOFOLLOW`),
  `0600` file permissions. Clipboard history, OS keychain keys, and extension secrets
  are **never** included.

---

## Manual Git Settings Sync

### Set Up Each Device

Create a trusted **private** remote repository, then initialize a separate local bare
repository per device:

```sh
git init --bare "$HOME/aerocast-sync.git"
git -C "$HOME/aerocast-sync.git" remote add origin git@example.org:me/aerocast.git
git -C "$HOME/aerocast-sync.git" ls-remote origin
```

Configure Git authentication (e.g. SSH agent) without embedding credentials in the URL
or TOML. Add the **absolute local path** and desired sync scopes to `~/.aerocast.toml`,
then reload AeroCast:

```toml
[sync]
include = ["config", "snippets", "favorites", "workspaces"]

[plugins."builtin.sync".preferences]
repository = "/home/me/aerocast-sync.git"
```

- `[sync] include` (supports `[os.<family>.sync]`) accepts any subset of `"config"`,
  `"snippets"`, `"favorites"`, and `"workspaces"`.
- Remove `repository` to opt out (local Git data is left intact).

### Commands

1. **Export Settings to Git** (`builtin.sync:export`) — publishes local snapshots and
   refuses to overwrite unseen remote config changes.
2. **Import Settings from Git** (`builtin.sync:import`) — reads from `origin` without
   pushing; conflicting configured values require explicit resolution.
3. **Sync Settings with Git** (`builtin.sync:sync`) — merges config per field against
   the device's last baseline (`refs/aerocast/baseline`), syncs configured extra scopes,
   and publishes merged changes.

### Branches & What Leaves the Device

AeroCast manipulates Git objects directly (`hash-object`, `mktree`, `commit-tree`)
without a working tree, hooks, or force-pushing:

- **`config` → `refs/heads/aerocast-settings` (`settings.toml`)**: six validated
  portable scalars only — `general.theme` (known presets), `general.dismiss-on-blur`,
  `general.clear-query-after-hide-secs`, `search.default-currency`, `search.max-results`,
  and `search.show-calculator`.
- **`snippets` → `refs/heads/aerocast-snippets` (`snippets.toml`, max 512 KiB)**:
  validated before transfer; refuses private key blocks (`PRIVATE KEY-----`) and
  secret-named snippets (`password`, `secret`, `token`, `api-key`, `credential`, `jwt`, etc.).
- **`workspaces` → `refs/heads/aerocast-workspaces` (`workspaces.json`, max 512 KiB)**:
  validated JSON; refuses secret-named workspaces, private key material, and URLs with
  embedded credentials or secret query parameters.

**Conflicts**: When both devices edit the same config field differently, AeroCast reports
both values without saving. Match one side, reload, and retry.

Clipboard history, `store.db`, OS keychain keys, plugin secrets, aliases, hotkeys, and
local paths are never pushed to Git.
