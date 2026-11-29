//! Putting text on the clipboard of the system.
//!
//! The text is first given to a helper program, because that is the way
//! that works on a desk. When no helper is there, the text is sent to the
//! terminal with OSC 52. That works over ssh as well.

/// How the text was put on the clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Method {
    /// A program on the system took the text.
    Program(String),
    /// The terminal took the text.
    Terminal,
    /// Nothing took the text.
    None,
}

impl Method {
    /// A short text for the user.
    pub fn describe(&self) -> &'static str {
        match self {
            Method::Program(_) => "copied to the clipboard",
            Method::Terminal => "copied to the clipboard of the terminal",
            Method::None => "no clipboard was found",
        }
    }
}

/// Put text on the clipboard.
pub async fn copy(text: &str) -> Method {
    let helpers: [(&str, &[&str]); 4] = [
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
        ("pbcopy", &[]),
    ];

    for (program, arguments) in helpers {
        if let Some(method) = copy_with_program(program, arguments, text).await {
            return method;
        }
    }

    // The terminal takes the text itself.
    if write_to_terminal(text) {
        return Method::Terminal;
    }

    Method::None
}

/// Give the text to a program. `None` means the program is not there or
/// did not want the text.
async fn copy_with_program(program: &str, arguments: &[&str], text: &str) -> Option<Method> {
    use tokio::io::AsyncWriteExt;

    let mut child = tokio::process::Command::new(program)
        .args(arguments)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;

    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(text.as_bytes()).await.is_err() {
            let _ = child.kill().await;
            return None;
        }
        let _ = stdin.shutdown().await;
    }

    match child.wait().await {
        Ok(status) if status.success() => Some(Method::Program(program.to_string())),
        _ => None,
    }
}

/// Send the text to the terminal with OSC 52.
fn write_to_terminal(text: &str) -> bool {
    use std::io::Write;

    let sequence = format!("\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let mut stdout = std::io::stdout();
    stdout
        .write_all(sequence.as_bytes())
        .and_then(|_| stdout.flush())
        .is_ok()
}

/// Turn bytes into text, the way base64 does.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let first = chunk[0] as u32;
        let second = *chunk.get(1).unwrap_or(&0) as u32;
        let third = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (first << 16) | (second << 8) | third;

        out.push(ALPHABET[(triple >> 18) as usize & 63] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(triple >> 6) as usize & 63] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[triple as usize & 63] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn text_is_turned_into_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
        assert_eq!(base64(b"/tmp/opencode"), "L3RtcC9vcGVuY29kZQ==");
    }
}
