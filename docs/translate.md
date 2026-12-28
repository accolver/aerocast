# Translate Text

Open **Translate Text** in AeroCast and type or paste text. To use a selection from another app, copy it first and open the command with an empty field. When clipboard access is enabled and the platform can verify the source, the view previews the copied text. Excluded apps, concealed data and unknown sources are filtered out. Otherwise, paste the text yourself. The plugin uses the displayed snapshot, not a fresh clipboard read when you press Enter.

The first result runs **Apertium** offline. Install `apertium` and the language pair on your system, and make sure the launcher can find the executable on `PATH`. The default direction is English to Spanish (`en-es`). To check the installation:

```sh
echo 'Hello world' | apertium -u -f txt en-es
```

To change direction or add **LibreTranslate**, edit `~/.aerocast.toml` and reload AeroCast:

```toml
[plugins."builtin.translate".preferences]
source = "en"
target = "es"
endpoint = "http://127.0.0.1:5000"
```

Use different two- or three-letter lowercase language codes supported by your provider. Omit `endpoint` for offline-only use. LibreTranslate requires `curl` and a server that accepts requests without an API key. Use an HTTPS origin, or HTTP on loopback. The optional `/translate` path is accepted. Do not put credentials, keys or tokens in the configuration.

Only activating **Send to … & copy** posts the full text and language pair to that server. Searching, typing and offline failures never trigger a request. Check the destination and text before sending; the preview shows only the first 80 characters. Requests bypass proxies and do not follow redirects.

Both actions copy the result with the clipboard concealment flag. Input is limited to 16 KiB, subject to the launcher's own query limits. A translation times out after 10 seconds.
