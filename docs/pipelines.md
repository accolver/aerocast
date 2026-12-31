# Pipelines

Open **Pipelines** from the launcher. Choose an example or type a recipe,
then press **Enter** to run it and copy the result. Searching only validates
the recipe. It never reads or changes the clipboard.

```text
clipboard | format json | copy
text Hello world | url encode | base64 encode | copy
screenshot | extract text | translate
screenshot | extract text | translate | copy
```

For text pipelines, use `clipboard` or `text VALUE`, then one to eight transforms, then `copy`.
The local transforms are `format json`, `base64 encode`, `base64 decode`,
`url encode` and `url decode`. Stage names are lowercase. `|` always separates
stages; surrounding whitespace is trimmed. Recipes fit on one line (1,024
bytes). Clipboard input and each transform result are limited to 64 KiB.
An error stops the pipeline before copying.

## Translate a screen region

Both screenshot recipes above copy the final translation. Press **Enter** to
hide the launcher, then select a region. The [Screenshots](screenshots.md)
provider recognizes text locally and removes its temporary image. Only the
translation goes to the clipboard. macOS and Windows request concealment; Linux uses the
ordinary system clipboard. This recipe does not read or require clipboard history.

Enable `builtin.screenshots` and `builtin.translate`, grant screen access and
install the [platform capture and OCR tools](screenshots.md#platform-setup).
On Windows the recipe requires the **Copy Text from Screen** command to be
available. Disabling this command or Translate also disables the recipe.
Install Apertium and the language pair selected in
`[plugins."builtin.translate".preferences]` (`source = "en"` and `target = "es"`
by default). Recognized text must fit in 16 KiB. Pipelines always use offline
translation, even when a LibreTranslate endpoint is configured. Cancellation,
denied access or translation failure leaves the clipboard untouched.

## Save a command

Add entries to `~/.aerocast.toml` and reload AeroCast's configuration:

```toml
[clipboard]
enabled = true

[plugins."builtin.pipelines".preferences]
pretty-json = "clipboard | format json | copy"
decode-link = "clipboard | url decode | copy"
translate-region = "screenshot | extract text | translate"

[hotkeys]
"builtin.pipelines:pretty-json" = "mod-shift-j"
"builtin.pipelines:translate-region" = "mod-shift-t"
```

Each preference name becomes a searchable command with the key
`builtin.pipelines:NAME`. Use 1–64 ASCII letters, digits, hyphens or
underscores. `search` and `interactive` are reserved. Invalid entries are
skipped. Test recipes in the Pipelines view to see validation errors.
Use `builtin.pipelines:search` to bind the view itself.

`clipboard.enabled` also enables clipboard history. The clipboard source
requires attributed, non-sensitive plain text from the platform's filtered
reader and respects configured app exclusions. Unknown sources are rejected
even if allowed for history. Literal input needs no clipboard read; avoid
saving secrets in plaintext configuration. Recipes cannot specify shell commands
or contact network services.
