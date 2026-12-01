use std::path::{Path, PathBuf};

/// How many matches are kept. A search in a big folder can find thousands
/// of them, and nobody reads them all.
pub const MAX_MATCHES: usize = 2000;

/// How many matches of one file are kept. A file with a thousand hits says
/// less than a file with ten.
const MAX_MATCHES_PER_FILE: usize = 100;

/// One place where the text was found.
#[derive(Debug, Clone)]
pub struct Match {
    /// The path, relative to the folder that was searched.
    pub path: PathBuf,
    /// The line the text is on, counting from 1.
    pub line: usize,
    /// The text of the line.
    pub text: String,
}

/// The matches of a search, with the place that is on the screen.
#[derive(Debug, Default)]
pub struct Results {
    /// The places where the text was found.
    pub matches: Vec<Match>,
    /// The folder that was searched.
    pub root: PathBuf,
    /// The text that was looked for.
    pub query: String,
    /// The match that is on the screen.
    pub selected: usize,
    /// Is the search still running?
    pub running: bool,
    /// Why the search failed, if it did.
    pub error: Option<String>,
    /// Were there more matches than the ones that are kept?
    pub more: bool,
}

impl Results {
    /// The match that is on the screen.
    pub fn current(&self) -> Option<&Match> {
        self.matches.get(self.selected)
    }

    /// Move the cursor one place up or down.
    ///
    /// The cursor stops at the ends, it does not jump around.
    pub fn move_by(&mut self, delta: isize) {
        if self.matches.is_empty() {
            self.selected = 0;
            return;
        }
        let last = self.matches.len() as isize - 1;
        let next = (self.selected as isize + delta).clamp(0, last);
        self.selected = next as usize;
    }
}

/// Look for the text in the files of a folder.
///
/// The work is done by ripgrep, because it is fast and because it knows
/// about .gitignore. When ripgrep is not installed, the user is told that
/// instead of getting nothing at all.
pub async fn search(root: &Path, query: &str, show_hidden: bool) -> Results {
    let mut results = Results {
        root: root.to_path_buf(),
        query: query.to_string(),
        running: true,
        ..Default::default()
    };

    let mut command = tokio::process::Command::new("rg");
    command
        // The line number is wanted, but not the file name on every line.
        .arg("--line-number")
        .arg("--no-heading")
        .arg("--color=never")
        // The path is ended by a zero byte, so a file name with a colon
        // in it does not make a mistake.
        .arg("--null")
        // A capital letter in the text means the case has to be right.
        .arg("--smart-case")
        .arg(format!("--max-count={MAX_MATCHES_PER_FILE}"))
        .arg("--no-messages");
    if show_hidden {
        command.arg("--hidden");
    }
    command.arg("--").arg(query).arg(".");
    command.current_dir(root);

    let output = match command.output().await {
        Ok(output) => output,
        Err(error) => {
            results.running = false;
            results.error = Some(if error.kind() == std::io::ErrorKind::NotFound {
                "ripgrep (rg) is not installed".to_string()
            } else {
                format!("The search could not be started: {error}")
            });
            return results;
        }
    };

    // Ripgrep uses 1 when it found nothing, and 2 when something went
    // wrong. 1 is not an error, it is an answer.
    if output.status.code() == Some(2) {
        results.running = false;
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        results.error = Some(if message.is_empty() {
            "The search failed".to_string()
        } else {
            message
        });
        return results;
    }

    let mut matches = parse(&output.stdout);
    // Ripgrep walks the folders in the order the disk gives them, so the
    // places that were found would move around every time. They are put in
    // order here, by the file and then by the line.
    matches.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.line.cmp(&right.line))
    });
    if matches.len() > MAX_MATCHES {
        matches.truncate(MAX_MATCHES);
        results.more = true;
    }
    results.matches = matches;
    results.running = false;
    results
}

/// Read the output of ripgrep.
///
/// The path is ended by a zero byte and the line number comes first, so a
/// file name with a colon in it and a line with a colon in it are both read
/// the right way.
fn parse(output: &[u8]) -> Vec<Match> {
    let mut matches = Vec::new();

    for line in output.split(|byte| *byte == b'\n') {
        let Some(zero) = line.iter().position(|byte| *byte == 0) else {
            continue;
        };

        let path = String::from_utf8_lossy(&line[..zero])
            .trim_start_matches("./")
            .to_string();
        let rest = &line[zero + 1..];

        let Some(colon) = rest.iter().position(|byte| *byte == b':') else {
            continue;
        };
        let number = String::from_utf8_lossy(&rest[..colon])
            .trim()
            .parse::<usize>()
            .unwrap_or(0);
        if number == 0 {
            continue;
        }
        let text = String::from_utf8_lossy(&rest[colon + 1..])
            .trim_end()
            .to_string();

        matches.push(Match {
            path: PathBuf::from(path),
            line: number,
            text,
        });
    }

    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_read_into_path_number_and_text() {
        let output = b"./src/app.rs\012:let x = 1;\n";
        let matches = parse(output);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].path, PathBuf::from("src/app.rs"));
        assert_eq!(matches[0].line, 12);
        assert_eq!(matches[0].text, "let x = 1;");
    }

    #[test]
    fn a_file_name_with_a_colon_in_it_is_read_the_right_way() {
        let output = b"./a:b.txt\02:beta hello\n";
        let matches = parse(output);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].path, PathBuf::from("a:b.txt"));
        assert_eq!(matches[0].line, 2);
        assert_eq!(matches[0].text, "beta hello");
    }

    #[test]
    fn a_line_with_a_colon_in_it_keeps_the_colon() {
        let output = b"./a.txt\07:key: value\n";
        let matches = parse(output);
        assert_eq!(matches[0].line, 7);
        assert_eq!(matches[0].text, "key: value");
    }

    #[test]
    fn many_lines_are_all_read() {
        let output = b"./a.txt\01:one\n./b.txt\02:two\n./c.txt\03:three\n";
        let matches = parse(output);
        assert_eq!(matches.len(), 3);
        assert_eq!(matches[2].path, PathBuf::from("c.txt"));
        assert_eq!(matches[2].line, 3);
    }

    #[test]
    fn rubbish_does_not_make_a_match() {
        // No zero byte, so there is no path.
        assert!(parse(b"12:hello\n").is_empty());
        // A line number that is not a number.
        assert!(parse(b"./a.txt\0x:hello\n").is_empty());
        // Nothing at all.
        assert!(parse(b"").is_empty());
    }

    #[test]
    fn the_places_are_put_in_order() {
        let output = b"./b.txt\02:two\n./a.txt\01:one\n./a.txt\03:three\n";
        let mut matches = parse(output);
        matches.sort_by(|left, right| {
            left.path
                .cmp(&right.path)
                .then_with(|| left.line.cmp(&right.line))
        });
        assert_eq!(matches[0].path, PathBuf::from("a.txt"));
        assert_eq!(matches[0].line, 1);
        assert_eq!(matches[1].line, 3);
        assert_eq!(matches[2].path, PathBuf::from("b.txt"));
    }

    #[test]
    fn the_cursor_stops_at_the_ends() {
        let mut results = Results {
            matches: vec![
                Match {
                    path: PathBuf::from("a"),
                    line: 1,
                    text: String::new(),
                },
                Match {
                    path: PathBuf::from("b"),
                    line: 2,
                    text: String::new(),
                },
            ],
            ..Default::default()
        };
        results.move_by(-1);
        assert_eq!(results.selected, 0);
        results.move_by(5);
        assert_eq!(results.selected, 1);
        results.move_by(-5);
        assert_eq!(results.selected, 0);
    }

    #[test]
    fn an_empty_result_has_no_cursor_place() {
        let mut results = Results::default();
        results.move_by(1);
        assert_eq!(results.selected, 0);
        assert!(results.current().is_none());
    }
}
