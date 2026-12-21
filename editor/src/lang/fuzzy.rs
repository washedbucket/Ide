//! Fuzzy matching and scoring for completion and quick open. The pattern's characters must appear in order in the
//! word, the first one at the start of a word part (the very start, after `_ - . / \ :` or a space, or a capital
//! in camelCase). Matches score more at word starts and part starts, for runs of consecutive characters and for
//! the same letter case; gaps cost a little.

const MAX_LEN: usize = 128;

const START: i32 = 8;
const PART: i32 = 6;
const RUN: i32 = 5;
const SAME_CASE: i32 = 1;
const GAP: i32 = 2;

#[derive(Default)]
pub struct Scorer {
    score: Vec<i32>,
    from: Vec<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub score: i32,
    pub positions: Vec<usize>,
}

fn is_separator(c: char) -> bool {
    matches!(c, '_' | '-' | '.' | '/' | '\\' | ':' | ' ' | '\t' | '(' | '<' | '[' | '{' | '"' | '\'')
}

/// How much a match at `j` is worth by its place in the word.
fn place(word: &[char], j: usize) -> i32 {
    if j == 0 {
        return START;
    }
    let (prev, c) = (word[j - 1], word[j]);
    if is_separator(prev)
        || (c.is_uppercase() && !prev.is_uppercase())
        || (c.is_alphanumeric() && !prev.is_alphanumeric())
    {
        PART
    } else {
        0
    }
}

const NONE: i32 = i32::MIN / 2;

impl Scorer {
    pub fn score(&mut self, pattern: &str, word: &str) -> Option<Match> {
        let p: Vec<char> = pattern.chars().take(MAX_LEN).collect();
        let w: Vec<char> = word.chars().take(MAX_LEN).collect();
        let (pn, wn) = (p.len(), w.len());
        if pn == 0 || pn > wn {
            return None;
        }
        let low = |c: char| c.to_lowercase().next().unwrap_or(c);
        let pl: Vec<char> = p.iter().map(|&c| low(c)).collect();
        let wl: Vec<char> = w.iter().map(|&c| low(c)).collect();
        // A quick in-order check before the table.
        let mut k = 0;
        for &c in &wl {
            if k < pn && c == pl[k] {
                k += 1;
            }
        }
        if k < pn {
            return None;
        }
        self.score.clear();
        self.score.resize(pn * wn, NONE);
        self.from.clear();
        self.from.resize(pn * wn, 0);
        for i in 0..pn {
            // The best score for pattern[..i] ending before j - 1 (a gap), and where it ended.
            let (mut best, mut best_at) = (NONE, 0usize);
            for j in i..wn {
                if i > 0 && j >= 2 && self.score[(i - 1) * wn + j - 2] > best {
                    best = self.score[(i - 1) * wn + j - 2];
                    best_at = j - 2;
                }
                if wl[j] != pl[i] {
                    continue;
                }
                let worth = 1 + place(&w, j) + if w[j] == p[i] { SAME_CASE } else { 0 };
                let cell = i * wn + j;
                if i == 0 {
                    if place(&w, j) > 0 {
                        self.score[cell] = worth;
                    }
                    continue;
                }
                let run = if j > 0 { self.score[(i - 1) * wn + j - 1] } else { NONE };
                let (total, from) = if run > NONE && run + RUN >= best - GAP {
                    (run + RUN + worth, j - 1)
                } else {
                    (best - GAP + worth, best_at)
                };
                if total > NONE / 2 {
                    self.score[cell] = total;
                    self.from[cell] = from as u16;
                }
            }
        }
        let last = (pn - 1) * wn;
        let (end, &score) =
            self.score[last..last + wn].iter().enumerate().max_by_key(|(j, s)| (**s, usize::MAX - j))?;
        if score <= NONE / 2 {
            return None;
        }
        let mut positions = vec![0; pn];
        let mut j = end;
        for i in (0..pn).rev() {
            positions[i] = j;
            j = self.from[i * wn + j] as usize;
        }
        Some(Match { score, positions })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(p: &str, w: &str) -> Option<i32> {
        Scorer::default().score(p, w).map(|m| m.score)
    }

    #[test]
    fn ranks_word_starts_and_runs() {
        assert!(s("fb", "fooBar").is_some());
        assert!(s("ob", "fooBar").is_none());
        assert!(s("xyz", "fooBar").is_none());
        assert!(s("get", "getValue") > s("get", "targetGetter"));
        assert!(s("gv", "getValue") > s("gv", "gravel"));
        assert!(s("Get", "GetValue") > s("get", "GetValue"));
        assert_eq!(Scorer::default().score("fb", "fooBar").unwrap().positions, vec![0, 3]);
        assert_eq!(Scorer::default().score("ab", "a_xb_ab").unwrap().positions, vec![5, 6]);
    }
}
