//! Text search inside one page. Accents, ligatures, line breaks and soft hyphens do not matter.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SearchOptions {
    pub match_case: bool,
    pub whole_words: bool,
}

/// Text around a match, and the match itself as UTF-16 positions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snippet {
    pub text: String,
    pub start: u32,
    pub length: u32,
}

pub(super) struct Needle {
    chars: Vec<char>,
    options: SearchOptions,
}

/// Writes the letters that a character stands for, without accents.
fn fold(value: char, match_case: bool, mut push: impl FnMut(char)) {
    let ligature = match value {
        '\u{fb00}' => "ff",
        '\u{fb01}' => "fi",
        '\u{fb02}' => "fl",
        '\u{fb03}' => "ffi",
        '\u{fb04}' => "ffl",
        'æ' => "ae",
        'œ' => "oe",
        _ => "",
    };
    if !ligature.is_empty() {
        ligature.chars().for_each(push);
        return;
    }
    // Combining accents that follow their letter.
    if ('\u{300}'..='\u{36f}').contains(&value) {
        return;
    }
    let base = match value {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'Á' | 'À' | 'Â' | 'Ä' | 'Ã' | 'Å' | 'Ā' | 'Ă' | 'Ą' => 'A',
        'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'É' | 'È' | 'Ê' | 'Ë' | 'Ē' | 'Ė' | 'Ę' | 'Ě' => 'E',
        'í' | 'ì' | 'î' | 'ï' | 'ī' => 'i',
        'Í' | 'Ì' | 'Î' | 'Ï' | 'Ī' => 'I',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ō' | 'ő' => 'o',
        'Ó' | 'Ò' | 'Ô' | 'Ö' | 'Õ' | 'Ō' | 'Ő' => 'O',
        'ú' | 'ù' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
        'Ú' | 'Ù' | 'Û' | 'Ü' | 'Ū' | 'Ů' | 'Ű' => 'U',
        'ç' | 'ć' | 'č' => 'c',
        'Ç' | 'Ć' | 'Č' => 'C',
        'ñ' | 'ń' | 'ň' => 'n',
        'Ñ' | 'Ń' | 'Ň' => 'N',
        '\u{2018}' | '\u{2019}' => '\'',
        '\u{201c}' | '\u{201d}' => '"',
        '\u{2010}' | '\u{2011}' | '\u{2013}' | '\u{2014}' => '-',
        other => other,
    };
    if match_case {
        push(base);
    } else {
        base.to_lowercase().for_each(push);
    }
}

/// PDFium marks a hyphen that only splits a word at the end of a line.
fn is_soft_hyphen(value: char) -> bool {
    matches!(value, '\u{2}' | '\u{ad}' | '\u{fffe}')
}

/// Folded letters with the index of the character they come from.
fn normalize(chars: &[char], match_case: bool) -> Vec<(char, usize)> {
    let mut folded: Vec<(char, usize)> = Vec::with_capacity(chars.len());
    let mut joining = false;
    for (index, &value) in chars.iter().enumerate() {
        if is_soft_hyphen(value) {
            joining = true;
        } else if value.is_whitespace() {
            if !joining && folded.last().is_some_and(|(last, _)| *last != ' ') {
                folded.push((' ', index));
            }
        } else if !value.is_control() {
            joining = false;
            fold(value, match_case, |value| folded.push((value, index)));
        }
    }
    folded
}

impl Needle {
    pub fn new(query: &str, options: SearchOptions) -> Option<Self> {
        let query: Vec<char> = query.trim().chars().collect();
        let chars: Vec<char> = normalize(&query, options.match_case)
            .into_iter()
            .map(|(value, _)| value)
            .collect();
        (!chars.is_empty()).then_some(Self { chars, options })
    }

    /// First and last character of each match.
    pub fn find(&self, page: &[char]) -> Vec<(usize, usize)> {
        let text = normalize(page, self.options.match_case);
        let length = self.chars.len();
        let mut found = Vec::new();
        let mut start = 0;
        while start + length <= text.len() {
            let matches = self
                .chars
                .iter()
                .zip(&text[start..])
                .all(|(wanted, (value, _))| wanted == value);
            let end = start + length;
            let word = |index: usize| text.get(index).is_some_and(|(c, _)| c.is_alphanumeric());
            if matches
                && !(self.options.whole_words && ((start > 0 && word(start - 1)) || word(end)))
            {
                found.push((text[start].1, text[end - 1].1));
                start = end;
            } else {
                start += 1;
            }
        }
        found
    }
}

pub(super) fn snippet(page: &[char], (first, last): (usize, usize)) -> Snippet {
    const BEFORE: usize = 24;
    const AFTER: usize = 60;
    let clean = |range: &[char]| {
        let mut text = String::new();
        for &value in range {
            if value.is_whitespace() {
                if !text.ends_with(' ') {
                    text.push(' ');
                }
            } else if !value.is_control() && !is_soft_hyphen(value) {
                text.push(value);
            }
        }
        text
    };
    // Start at a word when there is one close to the match.
    let mut start = first.saturating_sub(BEFORE);
    if start > 0
        && let Some(space) = page[start..first].iter().position(|c| c.is_whitespace())
    {
        start += space + 1;
    }
    let before = clean(&page[start..first]);
    let hit = clean(&page[first..=last]);
    let after = clean(&page[last + 1..(last + 1 + AFTER).min(page.len())]);
    let units = |text: &str| text.encode_utf16().count() as u32;
    let before = before.trim_start();
    Snippet {
        start: units(before),
        length: units(&hit),
        text: format!("{before}{hit}{after}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(page: &str, query: &str, options: SearchOptions) -> Vec<String> {
        let page: Vec<char> = page.chars().collect();
        Needle::new(query, options).map_or_else(Vec::new, |needle| {
            needle
                .find(&page)
                .into_iter()
                .map(|(first, last)| page[first..=last].iter().collect())
                .collect()
        })
    }

    #[test]
    fn accents_case_and_line_breaks_are_ignored() {
        let any = SearchOptions::default();
        assert_eq!(find("La Edición\r\nedicion", "edición", any).len(), 2);
        assert_eq!(find("uno\r\n  dos", "uno dos", any), ["uno\r\n  dos"]);
        assert_eq!(find("compu\u{2}\r\ntadora", "computadora", any).len(), 1);
        assert_eq!(find("e\u{fb03}caz", "eficaz", any).len(), 0);
        assert_eq!(find("e\u{fb01}caz", "eficaz", any).len(), 1);
        assert!(find("texto", "   ", any).is_empty());
    }

    #[test]
    fn options_limit_the_matches() {
        let case = SearchOptions {
            match_case: true,
            ..Default::default()
        };
        assert_eq!(find("Sol sol SOL", "sol", case), ["sol"]);
        let words = SearchOptions {
            whole_words: true,
            ..Default::default()
        };
        assert_eq!(find("sol, solar girasol (Sol)", "sol", words).len(), 2);
    }

    #[test]
    fn snippets_point_at_the_match() {
        let page: Vec<char> = "Un párrafo largo con\r\nla palabra clave dentro"
            .chars()
            .collect();
        let hit = Needle::new("clave", SearchOptions::default())
            .unwrap()
            .find(&page)[0];
        let snippet = snippet(&page, hit);
        let units: Vec<u16> = snippet.text.encode_utf16().collect();
        let range = snippet.start as usize..(snippet.start + snippet.length) as usize;
        assert_eq!(String::from_utf16_lossy(&units[range]), "clave");
        assert!(!snippet.text.contains('\n'));
    }
}
