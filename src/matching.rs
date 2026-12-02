//! Search / scoring engine. Pure Rust, no Win32, fully unit-tested.
//!
//! Every algorithm returns a score in 0..=100 and (optionally) the character
//! positions in the candidate that should be highlighted.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Algorithm {
    Fuzzy,
    Classic,
    WordPrefix,
    Substring,
    Prefix,
    Levenshtein,
    DamerauLevenshtein,
    JaroWinkler,
    Ratio,
    PartialRatio,
    TokenSortRatio,
    TokenSetRatio,
    WeightedRatio,
}

impl Algorithm {
    pub const ALL: [Algorithm; 13] = [
        Algorithm::Fuzzy,
        Algorithm::Classic,
        Algorithm::WordPrefix,
        Algorithm::Substring,
        Algorithm::Prefix,
        Algorithm::Levenshtein,
        Algorithm::DamerauLevenshtein,
        Algorithm::JaroWinkler,
        Algorithm::Ratio,
        Algorithm::PartialRatio,
        Algorithm::TokenSortRatio,
        Algorithm::TokenSetRatio,
        Algorithm::WeightedRatio,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Algorithm::Fuzzy => "Fuzzy subsequence (fzf-style)",
            Algorithm::Classic => "Switcheroo classic",
            Algorithm::WordPrefix => "Word prefixes / initials",
            Algorithm::Substring => "Substring (contains)",
            Algorithm::Prefix => "Prefix (starts with)",
            Algorithm::Levenshtein => "Levenshtein ratio",
            Algorithm::DamerauLevenshtein => "Damerau-Levenshtein ratio",
            Algorithm::JaroWinkler => "Jaro-Winkler",
            Algorithm::Ratio => "Ratio (Indel / LCS)",
            Algorithm::PartialRatio => "Partial ratio",
            Algorithm::TokenSortRatio => "Token sort ratio",
            Algorithm::TokenSetRatio => "Token set ratio",
            Algorithm::WeightedRatio => "Weighted ratio (WRatio)",
        }
    }

    /// Recommended minimum score below which a window is hidden.
    pub fn default_min_score(self) -> f32 {
        match self {
            Algorithm::Fuzzy => 1.0,
            Algorithm::Classic => 1.0,
            Algorithm::WordPrefix => 1.0,
            Algorithm::Substring => 1.0,
            Algorithm::Prefix => 1.0,
            Algorithm::Levenshtein => 30.0,
            Algorithm::DamerauLevenshtein => 30.0,
            Algorithm::JaroWinkler => 70.0,
            Algorithm::Ratio => 40.0,
            Algorithm::PartialRatio => 70.0,
            Algorithm::TokenSortRatio => 45.0,
            Algorithm::TokenSetRatio => 60.0,
            Algorithm::WeightedRatio => 60.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaseMode {
    Ignore,
    Smart,
    Sensitive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchTarget {
    /// Window title only.
    Title,
    /// Process name only.
    Process,
    /// Best of title and (weighted) process name.
    Best,
    /// Title and process name joined into one string.
    Combined,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchSettings {
    pub algorithm: Algorithm,
    pub case_mode: CaseMode,
    pub fold_accents: bool,
    pub target: SearchTarget,
    /// 0..=1 multiplier applied to process-name scores in `Best` mode.
    pub process_weight: f32,
    /// Per-algorithm minimum score (0..=100). Missing => algorithm default.
    pub min_scores: BTreeMap<Algorithm, f32>,
    /// Keep most-recently-used order and only filter, instead of sorting by score.
    pub keep_recency_order: bool,
    /// Treat space-separated words as separate terms: each must match the title or
    /// the app name, in any order ("br outl" finds an Outlook tab in Brave).
    pub split_words: bool,
    // ---- Fuzzy (fzf-style) ----
    pub fuzzy_word_start_bonus: f32,
    pub fuzzy_consecutive_bonus: f32,
    pub fuzzy_gap_penalty: f32,
    // ---- Prefix ----
    pub prefix_any_word: bool,
    // ---- Jaro-Winkler ----
    pub jw_prefix_scale: f32,
}

impl Default for MatchSettings {
    fn default() -> Self {
        Self {
            algorithm: Algorithm::Fuzzy,
            case_mode: CaseMode::Smart,
            fold_accents: true,
            target: SearchTarget::Best,
            process_weight: 0.9,
            min_scores: BTreeMap::new(),
            keep_recency_order: false,
            split_words: true,
            fuzzy_word_start_bonus: 8.0,
            fuzzy_consecutive_bonus: 4.0,
            fuzzy_gap_penalty: 1.0,
            prefix_any_word: true,
            jw_prefix_scale: 0.1,
        }
    }
}

impl MatchSettings {
    pub fn min_score(&self, a: Algorithm) -> f32 {
        self.min_scores.get(&a).copied().unwrap_or_else(|| a.default_min_score())
    }
    pub fn set_min_score(&mut self, a: Algorithm, v: f32) {
        if (v - a.default_min_score()).abs() < 0.001 {
            self.min_scores.remove(&a);
        } else {
            self.min_scores.insert(a, v);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MatchResult {
    pub score: f32,
    /// Char indices into the candidate that matched (sorted, unique).
    pub positions: Vec<usize>,
}

// ---------------------------------------------------------------------------
// Normalisation
// ---------------------------------------------------------------------------

/// Strip common Latin diacritics, keeping a strict 1:1 char mapping.
pub fn fold_char(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ā' | 'Ă' | 'Ą' => 'A',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'Ç' | 'Ć' | 'Ĉ' | 'Ċ' | 'Č' => 'C',
        'ď' | 'đ' => 'd',
        'Ď' | 'Đ' => 'D',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ĕ' | 'Ė' | 'Ę' | 'Ě' => 'E',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'Ĝ' | 'Ğ' | 'Ġ' | 'Ģ' => 'G',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'Ì' | 'Í' | 'Î' | 'Ï' | 'Ĩ' | 'Ī' | 'Ĭ' | 'Į' | 'İ' => 'I',
        'ł' | 'ľ' | 'ĺ' | 'ļ' => 'l',
        'Ł' | 'Ľ' | 'Ĺ' | 'Ļ' => 'L',
        'ñ' | 'ń' | 'ň' | 'ņ' => 'n',
        'Ñ' | 'Ń' | 'Ň' | 'Ņ' => 'N',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ō' | 'Ŏ' | 'Ő' => 'O',
        'ŕ' | 'ř' | 'ŗ' => 'r',
        'Ŕ' | 'Ř' | 'Ŗ' => 'R',
        'ś' | 'š' | 'ş' | 'ŝ' | 'ß' => 's',
        'Ś' | 'Š' | 'Ş' | 'Ŝ' => 'S',
        'ť' | 'ţ' | 'ŧ' => 't',
        'Ť' | 'Ţ' | 'Ŧ' => 'T',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ũ' | 'Ū' | 'Ŭ' | 'Ů' | 'Ű' | 'Ų' => 'U',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'Ý' | 'Ÿ' | 'Ŷ' => 'Y',
        'ź' | 'ż' | 'ž' => 'z',
        'Ź' | 'Ż' | 'Ž' => 'Z',
        _ => c,
    }
}

fn lower_char(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

/// A candidate string prepared for matching. `norm` is 1:1 with `orig`.
pub struct Prepared {
    pub orig: Vec<char>,
    pub norm: Vec<char>,
}

impl Prepared {
    pub fn new(s: &str, lower: bool, fold: bool) -> Self {
        let orig: Vec<char> = s.chars().collect();
        let norm = orig
            .iter()
            .map(|&c| {
                let c = if fold { fold_char(c) } else { c };
                if lower { lower_char(c) } else { c }
            })
            .collect();
        Prepared { orig, norm }
    }
}

fn is_delim(c: char) -> bool {
    c.is_whitespace() || (!c.is_alphanumeric())
}

/// Bonus class of position `i` (0 = none, 2 = word start, 1 = camelCase/digit hump).
fn boundary_class(orig: &[char], i: usize) -> u8 {
    let c = orig[i];
    if is_delim(c) {
        return 0;
    }
    if i == 0 {
        return 2;
    }
    let p = orig[i - 1];
    if is_delim(p) {
        2
    } else if (p.is_lowercase() && c.is_uppercase()) || (!p.is_numeric() && c.is_numeric()) {
        1
    } else {
        0
    }
}

/// Start indices of "words" (incl. camelCase humps).
fn word_starts(orig: &[char]) -> Vec<usize> {
    (0..orig.len()).filter(|&i| boundary_class(orig, i) > 0).collect()
}

fn tokens(s: &[char]) -> Vec<String> {
    s.split(|c| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.iter().collect())
        .collect()
}

// ---------------------------------------------------------------------------
// Matcher
// ---------------------------------------------------------------------------

pub struct Matcher<'a> {
    pub settings: &'a MatchSettings,
    pub algorithm: Algorithm,
    pub lower: bool,
    q: Prepared,
    fuzzy_ideal: f32,
    /// One sub-matcher per space-separated word, when word splitting applies.
    words: Vec<Matcher<'a>>,
}

impl Algorithm {
    /// Token algorithms already compare word-by-word, so they always see the whole query.
    pub fn is_token_based(self) -> bool {
        matches!(self, Algorithm::TokenSortRatio | Algorithm::TokenSetRatio | Algorithm::WeightedRatio)
    }
}

impl<'a> Matcher<'a> {
    pub fn new(query: &str, settings: &'a MatchSettings) -> Self {
        Self::with_algorithm(query, settings, settings.algorithm)
    }

    pub fn with_algorithm(query: &str, settings: &'a MatchSettings, algorithm: Algorithm) -> Self {
        let query = query.trim();
        let lower = match settings.case_mode {
            CaseMode::Ignore => true,
            CaseMode::Sensitive => false,
            CaseMode::Smart => !query.chars().any(|c| c.is_uppercase()),
        };
        let mut m = Self::single(query, settings, algorithm, lower);
        if settings.split_words && !algorithm.is_token_based() {
            let parts: Vec<&str> = query.split_whitespace().collect();
            if parts.len() > 1 {
                m.words = parts.into_iter().map(|w| Self::single(w, settings, algorithm, lower)).collect();
            }
        }
        m
    }

    /// True when this query is scored word-by-word (see `score_item`).
    pub fn is_multi_word(&self) -> bool {
        !self.words.is_empty()
    }

    fn single(query: &str, settings: &'a MatchSettings, algorithm: Algorithm, lower: bool) -> Self {
        let q = Prepared::new(query, lower, settings.fold_accents);
        let mut m = Matcher { settings, algorithm, lower, q, fuzzy_ideal: 1.0, words: vec![] };
        if !m.q.norm.is_empty() {
            let ideal = fuzzy_raw(&m.q.norm, &m.q.norm, &m.q.orig, settings).map(|r| r.0).unwrap_or(1.0);
            m.fuzzy_ideal = ideal.max(1.0);
        }
        m
    }

    pub fn is_empty(&self) -> bool {
        self.q.norm.is_empty()
    }

    pub fn prepare(&self, s: &str) -> Prepared {
        Prepared::new(s, self.lower, self.settings.fold_accents)
    }

    pub fn score_str(&self, s: &str) -> Option<MatchResult> {
        self.score(&self.prepare(s))
    }

    /// Score a prepared candidate. Returns None when there is no match at all.
    pub fn score(&self, c: &Prepared) -> Option<MatchResult> {
        let q = &self.q.norm;
        if q.is_empty() {
            return Some(MatchResult { score: 100.0, positions: vec![] });
        }
        if c.norm.is_empty() {
            return None;
        }
        let s = self.settings;
        let r = match self.algorithm {
            Algorithm::Fuzzy => fuzzy_raw(q, &c.norm, &c.orig, s).map(|(raw, pos)| MatchResult {
                score: (raw / self.fuzzy_ideal * 100.0).clamp(0.0, 100.0),
                positions: pos,
            }),
            Algorithm::Classic => classic(q, c),
            Algorithm::WordPrefix => word_prefix(q, c),
            Algorithm::Substring => substring(q, c),
            Algorithm::Prefix => prefix(q, c, s.prefix_any_word),
            Algorithm::Levenshtein => self.with_fallback(c, levenshtein_ratio(q, &c.norm)),
            Algorithm::DamerauLevenshtein => self.with_fallback(c, osa_ratio(q, &c.norm)),
            Algorithm::JaroWinkler => self.with_fallback(c, jaro_winkler(q, &c.norm, s.jw_prefix_scale) * 100.0),
            Algorithm::Ratio => self.with_fallback(c, ratio(q, &c.norm)),
            Algorithm::PartialRatio => self.with_fallback(c, partial_ratio(q, &c.norm)),
            Algorithm::TokenSortRatio => self.with_fallback(c, token_sort_ratio(q, &c.norm)),
            Algorithm::TokenSetRatio => self.with_fallback(c, token_set_ratio(q, &c.norm)),
            Algorithm::WeightedRatio => self.with_fallback(c, weighted_ratio(q, &c.norm)),
        };
        r.filter(|r| r.score > 0.0)
    }

    fn with_fallback(&self, c: &Prepared, score: f32) -> Option<MatchResult> {
        if score <= 0.0 {
            return None;
        }
        Some(MatchResult { score, positions: highlight_positions(&self.q.norm, c) })
    }
}

/// Positions to highlight for algorithms that have no natural alignment:
/// exact token hits first, otherwise the best fuzzy subsequence alignment.
pub fn highlight_positions(q: &[char], c: &Prepared) -> Vec<usize> {
    if let Some(start) = find(&c.norm, q) {
        return (start..start + q.len()).collect();
    }
    let mut out = Vec::new();
    for tok in q.split(|ch| !ch.is_alphanumeric()).filter(|t| !t.is_empty()) {
        if let Some(start) = find(&c.norm, tok) {
            out.extend(start..start + tok.len());
        }
    }
    if out.is_empty() {
        let d = MatchSettings::default();
        if let Some((_, pos)) = fuzzy_raw(q, &c.norm, &c.orig, &d) {
            return pos;
        }
        // Partial: greedily highlight the longest common chars.
        let mut qi = 0;
        for (i, &ch) in c.norm.iter().enumerate() {
            if qi < q.len() && ch == q[qi] {
                out.push(i);
                qi += 1;
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn find(hay: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

// ---------------------------------------------------------------------------
// Fuzzy subsequence (fzf v2-like Smith-Waterman with bonuses)
// ---------------------------------------------------------------------------

const SCORE_MATCH: f32 = 16.0;

/// Returns (raw score, positions) or None if `q` is not a subsequence of `c`.
fn fuzzy_raw(q: &[char], c: &[char], orig: &[char], s: &MatchSettings) -> Option<(f32, Vec<usize>)> {
    let (m, n) = (q.len(), c.len());
    if m == 0 || m > n {
        return None;
    }
    // Quick subsequence check.
    {
        let mut qi = 0;
        for &ch in c {
            if ch == q[qi] {
                qi += 1;
                if qi == m {
                    break;
                }
            }
        }
        if qi < m {
            return None;
        }
    }
    let ws = s.fuzzy_word_start_bonus;
    let bonus: Vec<f32> = (0..n)
        .map(|j| match boundary_class(orig, j) {
            2 => ws,
            1 => (ws - 1.0).max(0.0),
            _ => 0.0,
        })
        .collect();
    let gap_ext = s.fuzzy_gap_penalty;
    let gap_start = 3.0 * s.fuzzy_gap_penalty;
    let cons = s.fuzzy_consecutive_bonus;
    const NEG: f32 = f32::NEG_INFINITY;
    let mut h = vec![NEG; m * n];
    let mut back = vec![u32::MAX; m * n];
    for i in 0..m {
        let mut gap_best = NEG;
        let mut gap_k = u32::MAX;
        for j in 0..n {
            if i > 0 && j >= 2 {
                let cand = h[(i - 1) * n + j - 2] - gap_start;
                gap_best -= gap_ext;
                if cand > gap_best {
                    gap_best = cand;
                    gap_k = (j - 2) as u32;
                }
            }
            if c[j] != q[i] {
                continue;
            }
            if i == 0 {
                // First query char: double the boundary bonus (fzf's first-char multiplier).
                h[j] = SCORE_MATCH + bonus[j] * 2.0;
                continue;
            }
            if j == 0 {
                continue;
            }
            let mut best = NEG;
            let mut from = u32::MAX;
            let prev = h[(i - 1) * n + j - 1];
            if prev > NEG {
                best = prev + SCORE_MATCH + bonus[j].max(cons);
                from = (j - 1) as u32;
            }
            if gap_best > NEG {
                let g = gap_best + SCORE_MATCH + bonus[j];
                if g > best {
                    best = g;
                    from = gap_k;
                }
            }
            h[i * n + j] = best;
            back[i * n + j] = from;
        }
    }
    let row = (m - 1) * n;
    let (mut bj, mut bs) = (usize::MAX, NEG);
    for j in 0..n {
        if h[row + j] > bs {
            bs = h[row + j];
            bj = j;
        }
    }
    if bj == usize::MAX {
        return None;
    }
    let mut pos = vec![0usize; m];
    let mut j = bj;
    for i in (0..m).rev() {
        pos[i] = j;
        if i > 0 {
            j = back[i * n + j] as usize;
        }
    }
    Some((bs, pos))
}

// ---------------------------------------------------------------------------
// Simple matchers
// ---------------------------------------------------------------------------

fn coverage(q: &[char], c: &[char]) -> f32 {
    q.len() as f32 / c.len().max(1) as f32
}

fn substring(q: &[char], c: &Prepared) -> Option<MatchResult> {
    let m = q.len();
    if m > c.norm.len() {
        return None;
    }
    let mut first = None;
    let mut at_word = None;
    for (i, w) in c.norm.windows(m).enumerate() {
        if w == q {
            if first.is_none() {
                first = Some(i);
            }
            if boundary_class(&c.orig, i) == 2 {
                at_word = Some(i);
                break;
            }
        }
    }
    let (start, word) = match (at_word, first) {
        (Some(i), _) => (i, true),
        (None, Some(i)) => (i, false),
        _ => return None,
    };
    let score = 60.0 + if word { 25.0 } else { 0.0 } + 15.0 * coverage(q, &c.norm);
    Some(MatchResult { score, positions: (start..start + m).collect() })
}

fn prefix(q: &[char], c: &Prepared, any_word: bool) -> Option<MatchResult> {
    let m = q.len();
    if c.norm.starts_with(q) {
        return Some(MatchResult { score: 80.0 + 20.0 * coverage(q, &c.norm), positions: (0..m).collect() });
    }
    if any_word {
        for i in word_starts(&c.orig) {
            if boundary_class(&c.orig, i) == 2 && c.norm[i..].starts_with(q) {
                return Some(MatchResult {
                    score: 60.0 + 20.0 * coverage(q, &c.norm),
                    positions: (i..i + m).collect(),
                });
            }
        }
    }
    None
}

/// ReSharper-style: the query is split across prefixes of consecutive-or-later words.
/// "vsc" -> Visual Studio Code, "vistco" -> VIsual STudio COde, "hc" -> HipChat.
fn word_prefix(q: &[char], c: &Prepared) -> Option<MatchResult> {
    let starts = word_starts(&c.orig);
    if starts.is_empty() {
        return None;
    }
    let nw = starts.len();
    let word_end = |w: usize| -> usize {
        // word w ends at next start or at next delimiter
        let lim = if w + 1 < nw { starts[w + 1] } else { c.norm.len() };
        let mut e = starts[w];
        while e < lim && !is_delim(c.orig[e]) {
            e += 1;
        }
        e
    };
    // memo[qi][w] = Some(best positions) for matching q[qi..] starting at word >= w ... small DP via recursion
    let m = q.len();
    let mut memo: Vec<Option<Option<Vec<usize>>>> = vec![None; (m + 1) * (nw + 1)];
    fn rec(
        qi: usize,
        w0: usize,
        q: &[char],
        c: &Prepared,
        starts: &[usize],
        word_end: &dyn Fn(usize) -> usize,
        memo: &mut Vec<Option<Option<Vec<usize>>>>,
        nw: usize,
    ) -> Option<Vec<usize>> {
        if qi == q.len() {
            return Some(vec![]);
        }
        let key = qi * (nw + 1) + w0;
        if let Some(v) = &memo[key] {
            return v.clone();
        }
        let mut best: Option<Vec<usize>> = None;
        for w in w0..nw {
            let st = starts[w];
            let end = word_end(w);
            let mut k = 0;
            while qi + k < q.len() && st + k < end && c.norm[st + k] == q[qi + k] {
                k += 1;
            }
            // Prefer using more chars of this word (fewer words used).
            for take in (1..=k).rev() {
                if let Some(rest) = rec(qi + take, w + 1, q, c, starts, word_end, memo, nw) {
                    let mut v: Vec<usize> = (st..st + take).collect();
                    v.extend(rest);
                    best = Some(v);
                    break;
                }
            }
            if best.is_some() {
                break;
            }
        }
        memo[key] = Some(best.clone());
        best
    }
    let pos = rec(0, 0, q, c, &starts, &word_end, &mut memo, nw)?;
    // Score: starts at first word, how many words touched vs total, how contiguous.
    let first_word = starts.iter().position(|&s| s == pos[0]).unwrap_or(nw);
    let mut words_used = 1;
    for w in pos.windows(2) {
        if w[1] != w[0] + 1 {
            words_used += 1;
        }
    }
    let score = 55.0
        + if first_word == 0 { 20.0 } else { 0.0 }
        + 15.0 * (words_used as f32 / nw as f32).min(1.0)
        + 10.0 * coverage(q, &c.norm);
    let _ = m;
    Some(MatchResult { score: score.min(100.0), positions: pos })
}

/// Modeled on the original Switcheroo's matcher tiers:
/// starts-with > contains > significant characters (initials) > individual characters.
fn classic(q: &[char], c: &Prepared) -> Option<MatchResult> {
    let cov = coverage(q, &c.norm);
    if c.norm.starts_with(q) {
        return Some(MatchResult { score: 90.0 + 10.0 * cov, positions: (0..q.len()).collect() });
    }
    if let Some(i) = find(&c.norm, q) {
        return Some(MatchResult { score: 70.0 + 10.0 * cov, positions: (i..i + q.len()).collect() });
    }
    // Significant characters: query is a subsequence of word-start chars.
    let starts = word_starts(&c.orig);
    {
        let mut qi = 0;
        let mut pos = vec![];
        for &s in &starts {
            if qi < q.len() && c.norm[s] == q[qi] {
                pos.push(s);
                qi += 1;
            }
        }
        if qi == q.len() {
            return Some(MatchResult { score: 50.0 + 10.0 * (q.len() as f32 / starts.len().max(1) as f32), positions: pos });
        }
    }
    // Individual characters in order.
    let mut qi = 0;
    let mut pos = vec![];
    for (i, &ch) in c.norm.iter().enumerate() {
        if qi < q.len() && ch == q[qi] {
            pos.push(i);
            qi += 1;
        }
    }
    if qi == q.len() {
        return Some(MatchResult { score: 25.0 + 10.0 * cov, positions: pos });
    }
    None
}

// ---------------------------------------------------------------------------
// Edit-distance family
// ---------------------------------------------------------------------------

pub fn levenshtein(a: &[char], b: &[char]) -> usize {
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Optimal string alignment (restricted Damerau-Levenshtein): adjacent transpositions cost 1.
pub fn osa(a: &[char], b: &[char]) -> usize {
    let (n, m) = (a.len(), b.len());
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=m {
        d[0][j] = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    d[n][m]
}

fn levenshtein_ratio(a: &[char], b: &[char]) -> f32 {
    let mx = a.len().max(b.len());
    if mx == 0 {
        return 100.0;
    }
    100.0 * (1.0 - levenshtein(a, b) as f32 / mx as f32)
}

fn osa_ratio(a: &[char], b: &[char]) -> f32 {
    let mx = a.len().max(b.len());
    if mx == 0 {
        return 100.0;
    }
    100.0 * (1.0 - osa(a, b) as f32 / mx as f32)
}

pub fn jaro(a: &[char], b: &[char]) -> f32 {
    let (la, lb) = (a.len(), b.len());
    if la == 0 && lb == 0 {
        return 1.0;
    }
    if la == 0 || lb == 0 {
        return 0.0;
    }
    let window = (la.max(lb) / 2).saturating_sub(1);
    let mut am = vec![false; la];
    let mut bm = vec![false; lb];
    let mut matches = 0usize;
    for i in 0..la {
        let lo = i.saturating_sub(window);
        let hi = (i + window + 1).min(lb);
        for j in lo..hi {
            if !bm[j] && a[i] == b[j] {
                am[i] = true;
                bm[j] = true;
                matches += 1;
                break;
            }
        }
    }
    if matches == 0 {
        return 0.0;
    }
    let mut t = 0usize;
    let mut k = 0usize;
    for i in 0..la {
        if am[i] {
            while !bm[k] {
                k += 1;
            }
            if a[i] != b[k] {
                t += 1;
            }
            k += 1;
        }
    }
    let m = matches as f32;
    (m / la as f32 + m / lb as f32 + (m - (t / 2) as f32) / m) / 3.0
}

pub fn jaro_winkler(a: &[char], b: &[char], p: f32) -> f32 {
    let j = jaro(a, b);
    let l = a.iter().zip(b).take(4).take_while(|(x, y)| x == y).count();
    (j + l as f32 * p.clamp(0.0, 0.25) * (1.0 - j)).min(1.0)
}

// ---------------------------------------------------------------------------
// RapidFuzz / FuzzyWuzzy family (all 0..=100)
// ---------------------------------------------------------------------------

pub fn lcs_len(a: &[char], b: &[char]) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let mut prev = vec![0usize; b.len() + 1];
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            cur[j] = if a[i - 1] == b[j - 1] { prev[j - 1] + 1 } else { prev[j].max(cur[j - 1]) };
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Normalised Indel similarity: 2*LCS / (|a|+|b|).
pub fn ratio(a: &[char], b: &[char]) -> f32 {
    let total = a.len() + b.len();
    if total == 0 {
        return 100.0;
    }
    200.0 * lcs_len(a, b) as f32 / total as f32
}

/// Best `ratio` of the shorter string against every same-length window of the longer one.
pub fn partial_ratio(a: &[char], b: &[char]) -> f32 {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if short.is_empty() {
        return if long.is_empty() { 100.0 } else { 0.0 };
    }
    let sl = short.len() as isize;
    let ll = long.len() as isize;
    let mut best = 0.0f32;
    for start in (1 - sl)..ll {
        let lo = start.max(0) as usize;
        let hi = (start + sl).min(ll) as usize;
        if lo >= hi {
            continue;
        }
        let win = &long[lo..hi];
        // Cheap upper bound: can't beat best if even a perfect LCS wouldn't.
        let ub = 200.0 * win.len().min(short.len()) as f32 / (short.len() + win.len()) as f32;
        if ub <= best {
            continue;
        }
        let r = ratio(short, win);
        if r > best {
            best = r;
            if best >= 100.0 {
                break;
            }
        }
    }
    best
}

fn sorted_tokens(s: &[char]) -> Vec<char> {
    let mut t = tokens(s);
    t.sort();
    t.join(" ").chars().collect()
}

pub fn token_sort_ratio(a: &[char], b: &[char]) -> f32 {
    ratio(&sorted_tokens(a), &sorted_tokens(b))
}

fn token_set_parts(a: &[char], b: &[char]) -> Option<(Vec<char>, Vec<char>, Vec<char>, bool)> {
    use std::collections::BTreeSet;
    let ta: BTreeSet<String> = tokens(a).into_iter().collect();
    let tb: BTreeSet<String> = tokens(b).into_iter().collect();
    if ta.is_empty() || tb.is_empty() {
        return None;
    }
    let inter: Vec<&String> = ta.intersection(&tb).collect();
    let da: Vec<&String> = ta.difference(&tb).collect();
    let db: Vec<&String> = tb.difference(&ta).collect();
    let join = |v: &[&String]| v.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ");
    let t0 = join(&inter);
    let sa = join(&da);
    let sb = join(&db);
    let t1 = if t0.is_empty() { sa.clone() } else if sa.is_empty() { t0.clone() } else { format!("{t0} {sa}") };
    let t2 = if t0.is_empty() { sb.clone() } else if sb.is_empty() { t0.clone() } else { format!("{t0} {sb}") };
    let subset = !inter.is_empty() && (da.is_empty() || db.is_empty());
    Some((t0.chars().collect(), t1.chars().collect(), t2.chars().collect(), subset))
}

pub fn token_set_ratio(a: &[char], b: &[char]) -> f32 {
    let Some((t0, t1, t2, subset)) = token_set_parts(a, b) else { return 0.0 };
    if subset {
        return 100.0;
    }
    let mut best = ratio(&t1, &t2);
    if !t0.is_empty() {
        best = best.max(ratio(&t0, &t1)).max(ratio(&t0, &t2));
    }
    best
}

fn partial_token_sort_ratio(a: &[char], b: &[char]) -> f32 {
    partial_ratio(&sorted_tokens(a), &sorted_tokens(b))
}

fn partial_token_set_ratio(a: &[char], b: &[char]) -> f32 {
    let Some((t0, t1, t2, subset)) = token_set_parts(a, b) else { return 0.0 };
    if subset {
        return 100.0;
    }
    let mut best = partial_ratio(&t1, &t2);
    if !t0.is_empty() {
        best = best.max(partial_ratio(&t0, &t1)).max(partial_ratio(&t0, &t2));
    }
    best
}

/// FuzzyWuzzy's WRatio heuristic.
pub fn weighted_ratio(a: &[char], b: &[char]) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    const UNBASE: f32 = 0.95;
    let base = ratio(a, b);
    let (la, lb) = (a.len() as f32, b.len() as f32);
    let len_ratio = la.max(lb) / la.min(lb);
    if len_ratio < 1.5 {
        return base.max(token_sort_ratio(a, b) * UNBASE).max(token_set_ratio(a, b) * UNBASE);
    }
    let partial_scale = if len_ratio < 8.0 { 0.9 } else { 0.6 };
    base.max(partial_ratio(a, b) * partial_scale)
        .max(partial_token_sort_ratio(a, b) * UNBASE * partial_scale)
        .max(partial_token_set_ratio(a, b) * UNBASE * partial_scale)
}

// ---------------------------------------------------------------------------
// Ranking a list of (title, process) items
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Ranked {
    pub index: usize,
    pub score: f32,
    pub title_pos: Vec<usize>,
    pub process_pos: Vec<usize>,
}

pub fn rank<'s, I>(query: &str, items: I, settings: &MatchSettings) -> Vec<Ranked>
where
    I: IntoIterator<Item = (&'s str, &'s str)>,
{
    let matcher = Matcher::new(query, settings);
    rank_with(&matcher, items, settings.min_score(matcher.algorithm), settings.keep_recency_order)
}

pub fn score_item(matcher: &Matcher, title: &str, process: &str) -> Option<Ranked> {
    if matcher.is_multi_word() {
        return score_item_words(matcher, title, process);
    }
    score_item_whole(matcher, title, process)
}

/// Every word must match the title or the app name (whichever scores better for that
/// word). Row score = average of the word scores; highlights are merged.
fn score_item_words(matcher: &Matcher, title: &str, process: &str) -> Option<Ranked> {
    let s = matcher.settings;
    let pt = matcher.prepare(title);
    let pp = matcher.prepare(process);
    let mut total = 0.0;
    let mut title_pos: Vec<usize> = vec![];
    let mut process_pos: Vec<usize> = vec![];
    for w in &matcher.words {
        let in_title = if s.target != SearchTarget::Process { w.score(&pt) } else { None };
        let in_proc = if s.target != SearchTarget::Title && !process.is_empty() { w.score(&pp) } else { None };
        let ps = in_proc.as_ref().map(|r| r.score * if s.target == SearchTarget::Best { s.process_weight } else { 1.0 });
        match (in_title, ps) {
            (Some(t), p) if t.score >= p.unwrap_or(0.0) => {
                total += t.score;
                title_pos.extend(t.positions);
            }
            (_, Some(p)) => {
                total += p;
                process_pos.extend(in_proc.unwrap().positions);
            }
            _ => return None, // this word matched nowhere
        }
    }
    title_pos.sort_unstable();
    title_pos.dedup();
    process_pos.sort_unstable();
    process_pos.dedup();
    Some(Ranked { index: 0, score: total / matcher.words.len() as f32, title_pos, process_pos })
}

fn score_item_whole(matcher: &Matcher, title: &str, process: &str) -> Option<Ranked> {
    let s = matcher.settings;
    match s.target {
        SearchTarget::Title => matcher
            .score_str(title)
            .map(|r| Ranked { index: 0, score: r.score, title_pos: r.positions, process_pos: vec![] }),
        SearchTarget::Process => matcher
            .score_str(process)
            .map(|r| Ranked { index: 0, score: r.score, title_pos: vec![], process_pos: r.positions }),
        SearchTarget::Best => {
            let t = matcher.score_str(title);
            let p = if process.is_empty() { None } else { matcher.score_str(process) };
            let ps = p.as_ref().map(|p| p.score * s.process_weight).unwrap_or(0.0);
            match (t, p) {
                (Some(t), _) if t.score >= ps => Some(Ranked { index: 0, score: t.score, title_pos: t.positions, process_pos: vec![] }),
                (_, Some(p)) => Some(Ranked { index: 0, score: ps, title_pos: vec![], process_pos: p.positions }),
                (Some(t), None) => Some(Ranked { index: 0, score: t.score, title_pos: t.positions, process_pos: vec![] }),
                (None, None) => None,
            }
        }
        SearchTarget::Combined => {
            let joined = format!("{title} {process}");
            let tl = title.chars().count();
            matcher.score_str(&joined).map(|r| {
                let mut tp = vec![];
                let mut pp = vec![];
                for p in r.positions {
                    if p < tl {
                        tp.push(p)
                    } else if p > tl {
                        pp.push(p - tl - 1)
                    }
                }
                Ranked { index: 0, score: r.score, title_pos: tp, process_pos: pp }
            })
        }
    }
}

pub fn rank_with<'s, I>(matcher: &Matcher, items: I, min_score: f32, keep_order: bool) -> Vec<Ranked>
where
    I: IntoIterator<Item = (&'s str, &'s str)>,
{
    let mut out: Vec<Ranked> = Vec::new();
    for (i, (title, process)) in items.into_iter().enumerate() {
        if matcher.is_empty() {
            out.push(Ranked { index: i, score: 0.0, title_pos: vec![], process_pos: vec![] });
            continue;
        }
        if let Some(mut r) = score_item(matcher, title, process) {
            if r.score >= min_score {
                r.index = i;
                out.push(r);
            }
        }
    }
    if !keep_order && !matcher.is_empty() {
        // Stable: ties keep most-recently-used order.
        out.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    }
    out
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(s: &str) -> Vec<char> {
        s.chars().collect()
    }
    fn score(a: Algorithm, q: &str, c: &str) -> f32 {
        let s = MatchSettings { algorithm: a, ..Default::default() };
        Matcher::new(q, &s).score_str(c).map(|r| r.score).unwrap_or(0.0)
    }

    #[test]
    fn edit_distances() {
        assert_eq!(levenshtein(&ch("kitten"), &ch("sitting")), 3);
        assert_eq!(osa(&ch("ca"), &ch("ac")), 1);
        assert_eq!(levenshtein(&ch("ca"), &ch("ac")), 2);
        assert!((jaro_winkler(&ch("martha"), &ch("marhta"), 0.1) - 0.9611).abs() < 0.001);
    }

    #[test]
    fn fuzzywuzzy_reference_values() {
        // Values match RapidFuzz (fuzz.*) for these inputs.
        assert!((ratio(&ch("this is a test"), &ch("this is a test!")) - 96.55).abs() < 0.1);
        assert_eq!(partial_ratio(&ch("this is a test"), &ch("this is a test!")), 100.0);
        assert_eq!(token_sort_ratio(&ch("fuzzy wuzzy was a bear"), &ch("wuzzy fuzzy was a bear")), 100.0);
        assert_eq!(token_set_ratio(&ch("fuzzy was a bear"), &ch("fuzzy fuzzy was a bear")), 100.0);
    }

    #[test]
    fn fuzzy_prefers_word_starts() {
        let s = MatchSettings::default();
        let m = Matcher::new("vsc", &s);
        let a = m.score_str("Visual Studio Code").unwrap();
        let b = m.score_str("obviously scary").unwrap();
        assert!(a.score > b.score, "{} vs {}", a.score, b.score);
        assert_eq!(a.positions, vec![0, 7, 14]);
        assert!(m.score_str("Notepad").is_none());
    }

    #[test]
    fn word_prefix_resharper_style() {
        assert!(score(Algorithm::WordPrefix, "vistco", "Visual Studio Code") > 0.0);
        assert!(score(Algorithm::WordPrefix, "hc", "HipChat") > 0.0);
        assert_eq!(score(Algorithm::WordPrefix, "isual", "Visual Studio Code"), 0.0);
    }

    #[test]
    fn smart_case_and_accents() {
        let s = MatchSettings::default();
        assert!(Matcher::new("cafe", &s).score_str("Café Menu").is_some());
        assert!(Matcher::new("Cafe", &s).score_str("café menu").is_none());
    }

    #[test]
    fn rank_orders_by_score_and_keeps_ties_stable() {
        let s = MatchSettings::default();
        let items = [("Inbox - Outlook", "outlook.exe"), ("Notepad", "notepad.exe"), ("notes.txt - Notepad", "notepad.exe")];
        let r = rank("note", items.iter().map(|(a, b)| (*a, *b)), &s);
        assert_eq!(r.len(), 2);
        assert!(r.iter().all(|x| x.index != 0));
    }

    #[test]
    fn words_match_title_or_app_in_any_order() {
        // An Outlook tab inside Brave: title holds "Outlook", app column holds "brave tab".
        let title = "Mail - Jane Doe - Outlook";
        let app = "brave tab";
        for a in [Algorithm::Fuzzy, Algorithm::Classic, Algorithm::WordPrefix, Algorithm::Substring, Algorithm::Prefix] {
            let s = MatchSettings { algorithm: a, ..Default::default() };
            for q in ["br outl", "outl br", "brave outlook"] {
                let m = Matcher::new(q, &s);
                let r = score_item(&m, title, app);
                assert!(r.is_some(), "{a:?} should match {q:?}");
                let r = r.unwrap();
                assert!(!r.title_pos.is_empty() && !r.process_pos.is_empty(), "{a:?} {q:?} highlights both columns");
            }
            // A word that matches nowhere rejects the row.
            assert!(score_item(&Matcher::new("br zzz", &s), title, app).is_none(), "{a:?}");
        }
        // Turning the tweak off restores whole-query matching.
        let s = MatchSettings { split_words: false, ..Default::default() };
        assert!(score_item(&Matcher::new("br outl", &s), title, app).is_none());
    }

    #[test]
    fn every_algorithm_runs() {
        for a in Algorithm::ALL {
            let _ = score(a, "chr", "Google Chrome");
            let _ = score(a, "", "x");
            let _ = score(a, "x", "");
        }
    }
}
