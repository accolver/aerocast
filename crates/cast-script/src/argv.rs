use super::*;

impl ScriptMetadata {
    pub fn argv(
        &self,
        values: &[SecretString],
    ) -> Result<Vec<SecretString>, (usize, &'static str)> {
        if values.len() != self.arguments.len() {
            return Err((0, "Incorrect argument count"));
        }
        self.arguments
            .iter()
            .zip(values)
            .enumerate()
            .map(|(i, (arg, value))| {
                let s = value.expose();
                if s.contains('\0') || s.len() > 8192 || (s.is_empty() && !arg.optional) {
                    return Err((i, "Required field missing or invalid (8192 bytes maximum)"));
                }
                if arg.arg_type == "dropdown"
                    && !s.is_empty()
                    && !arg.data.iter().any(|choice| choice.value == s)
                {
                    return Err((i, "Invalid choice"));
                }
                Ok(if arg.percent_encoded {
                    SecretString::new(percent_encode_rfc3986(s))
                } else {
                    value.clone()
                })
            })
            .collect()
    }
}

/// Ordered executable candidates, never paths supplied by the script.
pub fn windows_interpreter(
    extension: &str,
    first_line: &str,
    allow_batch: bool,
) -> Option<&'static [&'static str]> {
    match extension.to_ascii_lowercase().as_str() {
        "ps1" => Some(&["pwsh.exe", "powershell.exe"]),
        "py" => Some(&["py.exe", "python.exe"]),
        "js" | "ts" => Some(&["bun.exe", "node.exe"]),
        "bat" | "cmd" if allow_batch => Some(&["cmd.exe"]),
        "sh" => {
            let shebang = first_line.strip_prefix("#!")?.trim();
            let name = shebang
                .strip_prefix("/usr/bin/env ")
                .or_else(|| shebang.strip_prefix("/usr/bin/"))
                .or_else(|| shebang.strip_prefix("/bin/"))
                .unwrap_or(shebang);
            match name {
                "sh" => Some(&["sh.exe"]),
                "bash" => Some(&["bash.exe"]),
                "zsh" => Some(&["zsh.exe"]),
                "dash" => Some(&["dash.exe"]),
                "fish" => Some(&["fish.exe"]),
                "python" => Some(&["python.exe"]),
                "python3" => Some(&["python3.exe"]),
                "node" => Some(&["node.exe"]),
                "bun" => Some(&["bun.exe"]),
                "ruby" => Some(&["ruby.exe"]),
                "perl" => Some(&["perl.exe"]),
                _ => None,
            }
        }
        _ => None,
    }
}

pub fn safe_batch_value(s: &str) -> bool {
    !s.chars()
        .any(|c| c.is_control() || "\"()&|<>^%!".contains(c))
}
