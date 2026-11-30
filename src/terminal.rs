//! Talking to the terminal itself, not to the program inside it.
//!
//! The terminal can know which folder the user is in. Then a shell prompt
//! can show it, and the user does not have to look for the folder he came
//! from.

use std::io::Write;
use std::path::Path;

/// Tell the terminal which folder rfn is in.
///
/// The code is called OSC 7. It does not move the cursor and does not
/// change the screen, so it is safe to send it while the window is up.
pub fn report_path(path: &Path) {
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]7;{}\x1b\\", file_url(path));
    let _ = out.flush();
}

/// The address of a folder, the way a browser writes it.
pub fn file_url(path: &Path) -> String {
    let mut url = String::from("file://");
    url.push_str(&host_name());
    url.push_str(&encode(path));
    url
}

/// The name of this computer.
///
/// The name is empty when it cannot be read. A terminal that needs a name
/// shows the path anyway.
fn host_name() -> String {
    let mut buffer = [0u8; 256];
    // The name of the computer is never longer than the buffer, so the
    // result is safe to use.
    let result = unsafe {
        libc::gethostname(buffer.as_mut_ptr() as *mut libc::c_char, buffer.len())
    };
    if result != 0 {
        return String::new();
    }
    let end = buffer
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(buffer.len());
    String::from_utf8_lossy(&buffer[..end]).into_owned()
}

/// Write the funny characters of a path the way a browser writes them.
///
/// A space is written as %20 and a letter that is not a letter stays as it
/// is. The slashes stay too, because they are the way the folders are
/// told apart.
fn encode(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'~'
            | b'/'
            | b':' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn a_plain_path_stays_as_it_is() {
        assert_eq!(encode(&PathBuf::from("/home/user/rfn")), "/home/user/rfn");
    }

    #[test]
    fn a_space_is_written_the_way_a_browser_writes_it() {
        assert_eq!(
            encode(&PathBuf::from("/home/user/my folder")),
            "/home/user/my%20folder"
        );
    }

    #[test]
    fn a_question_mark_and_a_hash_are_written_the_right_way() {
        assert_eq!(encode(&PathBuf::from("/a?b#c")), "/a%3Fb%23c");
    }

    #[test]
    fn a_letter_that_is_not_a_letter_is_written_as_bytes() {
        // "ä" is two bytes in UTF-8, so it becomes two groups.
        assert_eq!(encode(&PathBuf::from("/ä")), "/%C3%A4");
    }

    #[test]
    fn the_address_starts_with_the_scheme_and_the_name() {
        let url = file_url(&PathBuf::from("/tmp"));
        assert!(url.starts_with("file://"), "{url}");
        assert!(url.ends_with("/tmp"), "{url}");
    }
}
