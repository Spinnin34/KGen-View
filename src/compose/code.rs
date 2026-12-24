//! Colors for source code. A single scanner covers the common languages: comments, strings,
//! numbers and keywords.
use super::theme::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Token {
    Plain,
    Keyword,
    Text,
    Number,
    Comment,
    Name,
}

impl Token {
    /// Colors with enough contrast over light backgrounds.
    pub fn color(self, plain: Color, muted: Color) -> Color {
        match self {
            Self::Plain => plain,
            Self::Keyword => Color::hex(0x8a2ba5),
            Self::Text => Color::hex(0x1c6b3a),
            Self::Number => Color::hex(0xa04100),
            Self::Comment => muted,
            Self::Name => Color::hex(0x1a56b0),
        }
    }
}

struct Language {
    keywords: &'static str,
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    quotes: &'static str,
    ignores_case: bool,
}

const C_LIKE: Language = Language {
    keywords: "",
    line: &["//"],
    block: Some(("/*", "*/")),
    quotes: "\"'",
    ignores_case: false,
};

fn language(name: &str) -> Option<Language> {
    Some(match name.to_ascii_lowercase().as_str() {
        "rust" | "rs" => Language {
            keywords: "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while",
            quotes: "\"",
            ..C_LIKE
        },
        "js" | "javascript" | "ts" | "typescript" | "jsx" | "tsx" => Language {
            keywords: "abstract any as async await boolean break case catch class const continue declare default delete do else enum export extends false finally for from function get if implements import in instanceof interface let new null number of private protected public readonly return set static string super switch this throw true try type typeof undefined var void while yield",
            quotes: "\"'`",
            ..C_LIKE
        },
        "java" | "kotlin" | "kt" | "scala" => Language {
            keywords: "abstract boolean break case catch char class companion continue data default do double else enum extends false final finally float for fun if implements import in instanceof int interface is long new null object open override package private protected public return sealed short static super switch this throw throws true try val var void when while",
            ..C_LIKE
        },
        "c" | "cpp" | "c++" | "h" | "hpp" | "cs" | "csharp" | "c#" => Language {
            keywords: "abstract async auto await base bool break case catch char class const constexpr continue decltype default delete do double else enum explicit extern false float for foreach friend get goto if in inline int interface internal long namespace new noexcept null nullptr operator out override params private protected public readonly record ref return sealed set short signed sizeof static string struct switch template this throw true try typedef typename union unsigned using var virtual void volatile while",
            ..C_LIKE
        },
        "go" | "golang" => Language {
            keywords: "bool break byte case chan const continue default defer else error fallthrough false float64 for func go goto if import int interface make map nil package range return rune select string struct switch true type var",
            quotes: "\"'`",
            ..C_LIKE
        },
        "swift" | "dart" | "php" => Language {
            keywords: "abstract and as async await break case catch class const continue default do echo else elseif enum extends false final finally for foreach func function guard if implements import in init interface let new nil null override private protected public return self static struct super switch this throw true try var void where while",
            ..C_LIKE
        },
        "python" | "py" => Language {
            keywords: "and as assert async await break class continue def del elif else except False finally for from global if import in is lambda match case None nonlocal not or pass raise return self True try while with yield",
            line: &["#"],
            block: Some(("\"\"\"", "\"\"\"")),
            ..C_LIKE
        },
        "bash" | "sh" | "shell" | "zsh" | "console" => Language {
            keywords: "case do done elif else esac exit export fi for function if in local return set then until while echo cd sudo",
            line: &["#"],
            block: None,
            ..C_LIKE
        },
        "powershell" | "ps1" | "pwsh" => Language {
            keywords: "begin break catch continue do else elseif end exit finally for foreach function if in param process return switch throw try until while",
            line: &["#"],
            block: Some(("<#", "#>")),
            ignores_case: true,
            ..C_LIKE
        },
        "ruby" | "rb" | "elixir" | "r" | "perl" => Language {
            keywords: "alias and begin break class def do else elsif end ensure false for function if in module next nil not or redo rescue return self super then true TRUE FALSE NULL undef unless until when while yield",
            line: &["#"],
            block: None,
            ..C_LIKE
        },
        "sql" => Language {
            keywords: "add all alter and as asc begin between by case check column commit constraint create cross default delete desc distinct drop else end exists foreign from full group having if in index inner insert into is join key left like limit not null offset on or order outer primary references returning right rollback select set table then union unique update values view when where with",
            line: &["--"],
            quotes: "'",
            ignores_case: true,
            ..C_LIKE
        },
        "json" | "json5" => Language {
            keywords: "true false null",
            ..C_LIKE
        },
        "yaml" | "yml" | "toml" | "ini" | "dockerfile" | "docker" | "conf" => Language {
            keywords: "true false null yes no on off FROM RUN CMD COPY ADD ENV ARG WORKDIR EXPOSE ENTRYPOINT",
            line: &["#", ";"],
            block: None,
            ..C_LIKE
        },
        "html" | "xml" | "svg" | "vue" => Language {
            keywords: "",
            line: &[],
            block: Some(("<!--", "-->")),
            ..C_LIKE
        },
        "css" | "scss" | "less" => Language {
            keywords: "important auto none inherit initial flex grid block inline absolute relative fixed",
            ..C_LIKE
        },
        "lua" => Language {
            keywords: "and break do else elseif end false for function goto if in local nil not or repeat return then true until while",
            line: &["--"],
            block: Some(("--[[", "]]")),
            ..C_LIKE
        },
        _ => return None,
    })
}

/// Pieces of the source, in order and without losing anything.
pub(super) fn tokens<'a>(source: &'a str, name: &str) -> Vec<(Token, &'a str)> {
    let Some(language) = language(name) else {
        return vec![(Token::Plain, source)];
    };
    let markup = matches!(name, "html" | "xml" | "svg" | "vue");
    let mut tokens: Vec<(Token, &str)> = Vec::new();
    let mut at = 0;
    let mut plain = 0;
    while let Some(value) = source[at..].chars().next() {
        let rest = &source[at..];
        let found = if let Some((open, close)) = language.block
            && rest.starts_with(open)
        {
            let end = rest[open.len()..]
                .find(close)
                .map_or(rest.len(), |end| open.len() + end + close.len());
            Some((Token::Comment, end))
        } else if language.line.iter().any(|mark| rest.starts_with(mark)) {
            Some((Token::Comment, rest.find('\n').unwrap_or(rest.len())))
        } else if language.quotes.contains(value) {
            let mut escaped = false;
            let end = rest
                .char_indices()
                .skip(1)
                .find(|(_, next)| {
                    let ends = !escaped && *next == value || *next == '\n' && value != '`';
                    escaped = !escaped && *next == '\\';
                    ends
                })
                .map_or(rest.len(), |(end, next)| end + usize::from(next != '\n'));
            Some((Token::Text, end))
        } else if value.is_ascii_digit() {
            let end = rest
                .find(|next: char| !next.is_ascii_alphanumeric() && next != '.' && next != '_')
                .unwrap_or(rest.len());
            Some((Token::Number, end))
        } else if value.is_alphabetic() || value == '_' {
            let end = rest
                .find(|next: char| !next.is_alphanumeric() && next != '_')
                .unwrap_or(rest.len());
            let word = &rest[..end];
            let keyword = language.keywords.split(' ').any(|keyword| {
                if language.ignores_case {
                    keyword.eq_ignore_ascii_case(word)
                } else {
                    keyword == word
                }
            });
            let before = source[..at].chars().next_back();
            let kind = if keyword {
                Token::Keyword
            } else if rest[end..].starts_with('(') || markup && matches!(before, Some('<' | '/')) {
                Token::Name
            } else {
                Token::Plain
            };
            if kind == Token::Plain {
                at += end;
                continue;
            }
            Some((kind, end))
        } else {
            None
        };
        if let Some((kind, length)) = found {
            if plain < at {
                tokens.push((Token::Plain, &source[plain..at]));
            }
            tokens.push((kind, &rest[..length]));
            at += length;
            plain = at;
        } else {
            at += value.len_utf8();
        }
    }
    if plain < source.len() {
        tokens.push((Token::Plain, &source[plain..]));
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_colored_without_losing_text() {
        let source = "fn main() {\n    let x = \"a\\\"b\"; // ñ\n    print(1.5);\n}";
        let list = tokens(source, "rust");
        assert_eq!(
            list.iter().map(|(_, text)| *text).collect::<String>(),
            source
        );
        assert!(list.contains(&(Token::Keyword, "fn")));
        assert!(list.contains(&(Token::Text, "\"a\\\"b\"")));
        assert!(list.contains(&(Token::Comment, "// ñ")));
        assert!(list.contains(&(Token::Number, "1.5")));
        assert!(list.contains(&(Token::Name, "print")));
        assert_eq!(tokens("abierta \"", "json").len(), 2);
    }

    #[test]
    fn colors_read_well_on_paper() {
        for token in [Token::Keyword, Token::Text, Token::Number, Token::Name] {
            let color = token.color(Color::hex(0), Color::hex(0x5d6675));
            assert!(color.contrast(Color::hex(0xf3f6fa)) >= 4.5, "{token:?}");
        }
    }
}
