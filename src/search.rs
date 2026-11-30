//! Fuzzy search over file names.
//!
//! The user types a few letters and every name that has those letters in
//! the same order is a match. "cfg" finds "config.toml", "src/main.rs" and
//! "app_cfg.rs".
//!
//! The names that match are put in the order of how well they match, so the
//! best one is under the cursor.

/// How much a match is worth.
const MATCH: i32 = 16;
/// The name starts here.
const BOUNDARY: i32 = 18;
/// A word starts here, after a dot or a dash.
const WORD: i32 = 12;
/// A capital letter follows a small one.
const CAMEL: i32 = 8;
/// The letters follow each other without a gap.
const CONSECUTIVE: i32 = 8;
/// The name ends here.
const END: i32 = 10;
/// The exact case was used.
const EXACT_CASE: i32 = 2;
/// Every character that is skipped costs this much.
const GAP: i32 = -3;

/// No score at all.
const NONE: i32 = i32::MIN / 4;

/// A search that is used for many names in a row.
///
/// The room for the letters is made once and used again, so looking at
/// 50 000 names does not make 50 000 piles of rubbish.
pub struct Search {
    query: Vec<char>,
    smart_case: bool,
    name: Vec<char>,
    row: Vec<i32>,
    next: Vec<i32>,
}

impl Search {
    /// Make a search for the query.
    pub fn new(query: &str) -> Self {
        let query: Vec<char> = query.chars().collect();
        // A capital letter in the query means the case has to be right.
        let smart_case = query.iter().any(|c| c.is_uppercase());
        Self {
            query,
            smart_case,
            name: Vec::new(),
            row: Vec::new(),
            next: Vec::new(),
        }
    }

    /// The score of a name for this query, or `None` when the name does not
    /// match.
    ///
    /// A higher score means a better match. The score is not a number that
    /// means something outside of this file; it is only used to sort the
    /// names.
    pub fn score(&mut self, name: &str) -> Option<i32> {
        let query = &self.query;
        let smart_case = self.smart_case;

        if query.is_empty() {
            return Some(0);
        }

        self.name.clear();
        self.name.extend(name.chars());
        let name = &self.name;

        if query.len() > name.len() {
            return None;
        }

        // `row[j]` is the best score when the last letter of the query sits
        // on the letter `j` of the name.
        self.row.clear();
        self.row.resize(name.len(), NONE);
        self.next.clear();
        self.next.resize(name.len(), NONE);

        for j in 0..name.len() {
            if same(query[0], name[j], smart_case) {
                self.row[j] =
                    GAP * j as i32 + MATCH + place(name, j) + case_bonus(query[0], name[j], smart_case);
            }
        }

        for i in 1..query.len() {
            // The best score of all the places the letter before could have
            // been, with the cost of the gap already taken off.
            let mut running = NONE;
            let last = i == query.len() - 1;
            for j in 0..name.len() {
                if j > 0 && self.row[j - 1] > NONE {
                    let value = self.row[j - 1] - GAP * (j - 1) as i32;
                    if value > running {
                        running = value;
                    }
                }

                self.next[j] = NONE;
                if !same(query[i], name[j], smart_case) {
                    continue;
                }

                // The name ends on this letter, that is worth something.
                let end = if last && j + 1 == name.len() { END } else { 0 };

                let mut best = NONE;
                if running > NONE {
                    best = running + GAP * (j as i32 - 1) + MATCH + place(name, j) + end
                        + case_bonus(query[i], name[j], smart_case);
                }

                // The letters sit right next to each other, that is worth more.
                if j > 0 && self.row[j - 1] > NONE && same(query[i - 1], name[j - 1], smart_case) {
                    let together = self.row[j - 1] + MATCH + place(name, j) + end
                        + case_bonus(query[i], name[j], smart_case)
                        + CONSECUTIVE;
                    if together > best {
                        best = together;
                    }
                }

                self.next[j] = best;
            }
            std::mem::swap(&mut self.row, &mut self.next);
        }

        self.row.iter().copied().filter(|value| *value > NONE).max()
    }
}

/// The score of a name for a query, or `None` when the name does not match.
#[cfg(test)]
pub fn score(query: &str, name: &str) -> Option<i32> {
    Search::new(query).score(name)
}

/// Do the two letters belong together?
///
/// When the query has a capital letter, the case has to be exactly right.
/// Plain letters are compared the quick way, because most names are plain.
fn same(query: char, name: char, smart_case: bool) -> bool {
    if smart_case {
        query == name
    } else if query.is_ascii() && name.is_ascii() {
        query.eq_ignore_ascii_case(&name)
    } else {
        query.to_lowercase().eq(name.to_lowercase())
    }
}

/// A small extra for the right case.
fn case_bonus(query: char, name: char, smart_case: bool) -> i32 {
    if smart_case && query == name {
        EXACT_CASE
    } else {
        0
    }
}

/// How good a place the letter sits in.
fn place(name: &[char], j: usize) -> i32 {
    if j == 0 {
        return BOUNDARY;
    }
    let before = name[j - 1];
    if before == '.' || before == '_' || before == '-' || before == ' ' || before == '/' {
        return WORD;
    }
    if before.is_lowercase() && name[j].is_uppercase() {
        return CAMEL;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_the_letters_in_order_matches() {
        assert!(score("cfg", "config.toml").is_some());
        assert!(score("cfg", "app_cfg.rs").is_some());
        assert!(score("abc", "a_b_c").is_some());
    }

    #[test]
    fn a_name_without_the_letters_does_not_match() {
        assert!(score("xyz", "config.toml").is_none());
        assert!(score("cb", "abc").is_none());
        assert!(score("toolong", "ab").is_none());
    }

    #[test]
    fn the_start_of_the_name_is_worth_more() {
        let start = score("cfg", "cfgfile").unwrap();
        let inside = score("cfg", "mycfgfile").unwrap();
        assert!(start > inside, "{start} should be more than {inside}");
    }

    #[test]
    fn the_start_of_a_word_is_worth_more() {
        let word = score("main", "main.rs").unwrap();
        let inside = score("main", "xmain.rs").unwrap();
        assert!(word > inside, "{word} should be more than {inside}");
    }

    #[test]
    fn letters_next_to_each_other_are_worth_more() {
        let together = score("abc", "xabcx").unwrap();
        let apart = score("abc", "xaxbxcx").unwrap();
        assert!(together > apart, "{together} should be more than {apart}");
    }

    #[test]
    fn an_exact_name_is_the_best_match() {
        let exact = score("main", "main").unwrap();
        let other = score("main", "main.rs").unwrap();
        assert!(exact > other, "{exact} should be more than {other}");
    }

    #[test]
    fn a_capital_letter_in_the_query_asks_for_the_right_case() {
        assert!(score("Cfg", "config.toml").is_none());
        assert!(score("Cfg", "Cfg.toml").is_some());
        assert!(score("cfg", "CONFIG.TOML").is_some());
    }

    #[test]
    fn an_empty_query_matches_everything() {
        assert_eq!(score("", "anything"), Some(0));
    }

    #[test]
    fn a_name_with_multi_byte_characters_works() {
        assert!(score("caf", "café.txt").is_some());
        assert!(score("é", "café.txt").is_some());
    }
}
