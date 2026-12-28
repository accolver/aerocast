# Contacts

Search local vCard (`.vcf`, RFC 6350 / vCard 3.0 & 4.0) contacts, view full contact
cards, copy details, or start an email or phone call using `builtin.contacts`.

## Sources & Configuration

By default, AeroCast scans `~/.local/share/aerocast/contacts` and `~/Contacts` (if present) for `.vcf` files.

To configure specific `.vcf` files or directories, set `sources` in `~/.aerocast.toml`
(colon-, comma-, or newline-separated; supports `~/`):

```toml
[plugins."builtin.contacts".preferences]
sources = "~/Contacts:~/Work/team.vcf"
```

Disable the plugin with `[plugins."builtin.contacts"] enabled = false`.

## Usage

1. Run **Search Contacts** (`builtin.contacts:search`).
2. Type one or more terms matching a contact's name, organization, title, email, phone number, address, or notes. Name prefix matches rank first.
3. Available actions (depending on populated fields):
   - **Copy Email** (`Enter` when an email is present)
   - **Copy Phone** (`Mod+Enter`)
   - **View Contact Card** — opens a Markdown detail view with organization, title, email, phone, address, birthday, and notes
   - **Send Email** — opens `mailto:<email>`
   - **Call** — opens `tel:<number>`
   - **Copy Address**

Supported vCard properties include `FN`, structured `N`, `ORG`, `TITLE`, `EMAIL`,
`TEL`, `ADR`, `BDAY`, and `NOTE`, with RFC line unfolding and escape decoding.

## Limits & Security

- Up to 4 MiB per `.vcf` file, 512 `.vcf` files per directory, and 5,000 contacts total. Parsed files are cached by modification time, size, and inode.
- Only absolute, regular (non-symlink) files and directories are read (`O_NOFOLLOW` on Unix); `..` traversal and symlinked `.vcf` files are rejected.
- `mailto:` and `tel:` targets are strictly validated before opening to block URI/header injection.
- Caches clear and all actions fail closed when the desktop session is locked.
