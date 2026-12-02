//! Human-readable documentation for each matching algorithm, shown in Settings.
//! Example scores are NOT hard-coded: the settings page runs the real matcher on
//! these (query, window title) pairs with the user's current tweaks.

use crate::matching::Algorithm;

pub struct AlgoDoc {
    pub tagline: &'static str,
    pub description: &'static str,
    pub how: &'static str,
    pub good_for: &'static str,
    pub weak_at: &'static str,
    pub examples: &'static [(&'static str, &'static str)],
}

pub fn doc(a: Algorithm) -> AlgoDoc {
    match a {
        Algorithm::Fuzzy => AlgoDoc {
            tagline: "Type any letters in order; word starts score highest. Recommended.",
            description: "The query's letters must appear in the title in the same order, but not necessarily next to each other. \
Among all the ways the letters could line up, it picks the best-scoring one. This is the algorithm used by fzf, \
VS Code's Ctrl+P, Sublime Text's Goto Anything and most modern command palettes.",
            how: "Each matched letter earns points. Letters at the start of a word (after a space, punctuation, or a camelCase hump) \
earn the word-start bonus, and the first letter of the query earns it twice. Letters directly after the previous match earn the \
consecutive bonus. Gaps between matched letters cost the gap penalty. The total is divided by the score the query would get \
against itself, giving 0–100.",
            good_for: "Abbreviations (\"vsc\" → Visual Studio Code), partial words, and typing as little as possible. It's fast and predictable.",
            weak_at: "Typos. A missing or swapped letter means no match at all.",
            examples: &[
                ("vsc", "Visual Studio Code"),
                ("vsc", "obviously scary.txt - Notepad"),
                ("mdn", "MDN Web Docs — Mozilla Firefox"),
                ("chrm", "New Tab - Google Chrome"),
                ("crhome", "New Tab - Google Chrome"),
            ],
        },
        Algorithm::Classic => AlgoDoc {
            tagline: "How the original Switcheroo ranks: starts-with > contains > initials > any letters.",
            description: "Modelled on the original .NET Switcheroo's four matchers. It tries each rule in turn and the first rule that \
matches decides the score band: (1) the title starts with the query, (2) the title contains the query, \
(3) the query matches the significant characters (first letters of words and camelCase humps), \
(4) the query's letters appear in order anywhere.",
            how: "Starts-with scores 90–100, contains 70–80, significant characters 50–60 and individual characters 25–35. \
Within a band, a query that covers more of the title scores slightly higher.",
            good_for: "Muscle memory from the original Switcheroo. The bands make the ranking easy to predict.",
            weak_at: "Within the \"any letters\" band it doesn't prefer tighter matches the way Fuzzy does. Typos don't match.",
            examples: &[
                ("note", "Notepad"),
                ("pad", "Untitled - Notepad"),
                ("hc", "HipChat"),
                ("ntpd", "Untitled - Notepad"),
                ("xyz", "Untitled - Notepad"),
            ],
        },
        Algorithm::WordPrefix => AlgoDoc {
            tagline: "ReSharper-style: the query is split across the beginnings of words.",
            description: "The query must be made of word prefixes taken in order: \"vistco\" matches VIsual STudio COde, \"hc\" \
matches HipChat, and \"gch\" matches Google CHrome. camelCase humps count as words. Letters from the middle of a word never match.",
            how: "It searches for a way to split the query into chunks, each one the start of a later word. Scores are 55–100. \
Bonuses go to matches that begin at the first word, touch more of the title's words, and cover more of the title.",
            good_for: "People who think in initials and abbreviations. It's very precise and rarely matches anything unexpected.",
            weak_at: "Mid-word text: \"pad\" won't find Notepad. Typos don't match.",
            examples: &[
                ("vsc", "Visual Studio Code"),
                ("vistco", "Visual Studio Code"),
                ("hc", "HipChat"),
                ("gch", "New Tab - Google Chrome"),
                ("pad", "Untitled - Notepad"),
            ],
        },
        Algorithm::Substring => AlgoDoc {
            tagline: "The title must contain exactly what you typed.",
            description: "A plain \"contains\" search, like Ctrl+F. The query must appear as one unbroken piece of the title.",
            how: "Scores are 60–100. +25 if the match begins at the start of a word, plus up to 15 for how much of the title the query covers.",
            good_for: "Very long or similar titles where you know an exact word, such as a file name or ticket number.",
            weak_at: "Abbreviations and typos. \"vsc\" finds nothing.",
            examples: &[
                ("studio", "Visual Studio Code"),
                ("udio", "Visual Studio Code"),
                ("pad", "Untitled - Notepad"),
                ("vsc", "Visual Studio Code"),
            ],
        },
        Algorithm::Prefix => AlgoDoc {
            tagline: "The title (or, optionally, any word in it) must start with what you typed.",
            description: "The strictest filter. By default it also accepts a match at the start of any word. Turn off \"any word\" \
to require the start of the whole title.",
            how: "A title prefix scores 80–100. A word prefix scores 60–80. Within each range, covering more of the title scores higher.",
            good_for: "Small window lists where you always type the beginning of the app or document name.",
            weak_at: "Anything that isn't at the start of a word.",
            examples: &[
                ("vis", "Visual Studio Code"),
                ("stu", "Visual Studio Code"),
                ("isu", "Visual Studio Code"),
            ],
        },
        Algorithm::Levenshtein => AlgoDoc {
            tagline: "Edit distance: how many single-letter edits turn the query into the title.",
            description: "Counts the minimum number of insertions, deletions and substitutions needed to turn one string into the other. \
The score is 100 × (1 − distance ÷ length of the longer string). It's the classic spelling-correction measure.",
            how: "kitten → sitting needs 3 edits, and the longer word has 7 letters, so the score is 100 × (1 − 3/7) ≈ 57. \
Because the whole title is compared, every untyped letter of a long title counts as an edit.",
            good_for: "Short titles you type almost in full, possibly with a typo.",
            weak_at: "Short queries against long window titles score very low. That's why the default minimum score is low. \
Try Partial ratio or Weighted ratio if you want typo tolerance on long titles.",
            examples: &[
                ("notepad", "Notepad"),
                ("notpad", "Notepad"),
                ("calculatr", "Calculator"),
                ("note", "Untitled - Notepad"),
            ],
        },
        Algorithm::DamerauLevenshtein => AlgoDoc {
            tagline: "Levenshtein, but swapping two adjacent letters counts as one edit.",
            description: "Optimal String Alignment (OSA), a restricted form of Damerau-Levenshtein distance. It's the same as Levenshtein \
except a transposition such as \"teh\" → \"the\" costs 1 edit instead of 2. Transpositions are the most common kind of typing mistake.",
            how: "The score is 100 × (1 − distance ÷ length of the longer string). \"ca\" vs \"ac\": Levenshtein distance 2, OSA distance 1.",
            good_for: "Fast typists who swap letters.",
            weak_at: "The same long-title problem as Levenshtein.",
            examples: &[
                ("ntoepad", "Notepad"),
                ("notepda", "Notepad"),
                ("calcualtor", "Calculator"),
            ],
        },
        Algorithm::JaroWinkler => AlgoDoc {
            tagline: "Similarity tuned for short strings, with extra credit for a shared beginning.",
            description: "Jaro similarity counts letters that match within a sliding window and penalises letters that are out of order. \
The Winkler step then boosts strings that share a prefix of up to 4 letters. It was designed for matching people's names.",
            how: "jaro = (m/|a| + m/|b| + (m − t)/m) / 3, where m is the number of matching letters and t is half the number of transpositions. \
Then JW = jaro + prefix × scale × (1 − jaro). The prefix scale is adjustable below (standard value 0.1, maximum 0.25).",
            good_for: "Short app names where you type the beginning: \"firef\" → Firefox, \"spot\" → Spotify.",
            weak_at: "Long titles with the important word at the end. The prefix bonus only helps at the start.",
            examples: &[
                ("firef", "Firefox"),
                ("spotfy", "Spotify"),
                ("martha", "marhta"),
                ("code", "Visual Studio Code"),
            ],
        },
        Algorithm::Ratio => AlgoDoc {
            tagline: "RapidFuzz / FuzzyWuzzy `ratio`: overall similarity based on the longest common subsequence.",
            description: "The normalised Indel similarity used by RapidFuzz's fuzz.ratio (and approximately by FuzzyWuzzy and Python's difflib): \
how many letters the two strings share in order, relative to their combined length.",
            how: "ratio = 200 × LCS ÷ (|query| + |title|). For example, \"this is a test\" vs \"this is a test!\" → 96.6.",
            good_for: "Comparing strings of similar length, with a little tolerance for typos.",
            weak_at: "Short query vs long title, like Levenshtein. It's the building block for the token and partial variants below.",
            examples: &[
                ("this is a test", "this is a test!"),
                ("notepad", "Notepad"),
                ("note", "Untitled - Notepad"),
            ],
        },
        Algorithm::PartialRatio => AlgoDoc {
            tagline: "Best `ratio` of your query against any same-length slice of the title.",
            description: "Slides the query along the title and keeps the best-matching window. This fixes ratio's long-title problem, \
because only the part of the title that looks like your query counts.",
            how: "For every alignment (including ones that overhang the ends), compute ratio(query, slice) and take the maximum. \
\"yankee\" vs \"new york yankees\" = 100.",
            good_for: "Typo-tolerant searching for a word somewhere inside long titles.",
            weak_at: "Very short queries: any title that contains the letter \"a\" scores 100 for the query \"a\". Keep the minimum score high (≈70).",
            examples: &[
                ("yankee", "new york yankees"),
                ("notpad", "Untitled - Notepad"),
                ("figma", "Design system – Figma"),
                ("xq", "Untitled - Notepad"),
            ],
        },
        Algorithm::TokenSortRatio => AlgoDoc {
            tagline: "Ignore word order: sort the words of both strings, then compare.",
            description: "Splits both strings into words (on spaces and punctuation), sorts the words alphabetically, \
joins them back together and runs ratio. \"code studio\" and \"Studio Code\" become identical.",
            how: "token_sort_ratio(a, b) = ratio(sorted_words(a), sorted_words(b)).",
            good_for: "Remembering the words but not their order.",
            weak_at: "Extra words in the title still lower the score. Short queries against long titles score low.",
            examples: &[
                ("code studio visual", "Visual Studio Code"),
                ("fuzzy wuzzy was a bear", "wuzzy fuzzy was a bear"),
                ("code", "Visual Studio Code"),
            ],
        },
        Algorithm::TokenSetRatio => AlgoDoc {
            tagline: "Ignore word order and extra words: a perfect score if all your words are in the title.",
            description: "Compares the sets of words. If every word you typed appears in the title (or the other way round), \
the score is 100. Otherwise it compares the shared words plus each side's leftovers, and keeps the best ratio.",
            how: "With I = sorted intersection, A = I + leftovers of the query and B = I + leftovers of the title: \
score = max(ratio(I, A), ratio(I, B), ratio(A, B)). A subset gives 100.",
            good_for: "Searching by whole words in any order, such as \"report pdf\" finding \"Q3 report.pdf - Acrobat\".",
            weak_at: "Partial words: \"stud\" isn't the word \"studio\", so it only gets partial credit.",
            examples: &[
                ("report pdf", "Q3 report.pdf - Adobe Acrobat"),
                ("code visual", "Visual Studio Code"),
                ("stud", "Visual Studio Code"),
            ],
        },
        Algorithm::WeightedRatio => AlgoDoc {
            tagline: "FuzzyWuzzy's WRatio: runs several algorithms and picks the best, scaled by length difference.",
            description: "A heuristic blend. For strings of similar length it takes the best of ratio, token sort and token set. \
When the lengths differ a lot (a short query against a long title), it adds the partial variants and scales them down a little.",
            how: "If the length ratio is < 1.5: max(ratio, 0.95·token_sort, 0.95·token_set). Otherwise: max(ratio, s·partial, \
0.95·s·partial_token_sort, 0.95·s·partial_token_set), with s = 0.9 (or 0.6 when one string is more than 8× longer).",
            good_for: "A good general-purpose typo-tolerant choice when you don't want to tune anything.",
            weak_at: "Harder to predict than the simple matchers. Short queries can match loosely, so keep the minimum score around 60.",
            examples: &[
                ("notpad", "Untitled - Notepad"),
                ("code visual", "Visual Studio Code"),
                ("chrome tab", "New Tab - Google Chrome"),
                ("xyz", "Visual Studio Code"),
            ],
        },
    }
}
