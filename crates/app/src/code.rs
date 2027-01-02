//! Colours for code in a message: words, text, numbers and remarks, which are much the same in most languages.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hue {
    Plain,
    Word,
    Text,
    Number,
    Remark,
}

impl Hue {
    pub fn class(self) -> &'static str {
        match self {
            Self::Plain => "",
            Self::Word => "code-word",
            Self::Text => "code-text",
            Self::Number => "code-number",
            Self::Remark => "code-remark",
        }
    }
}

struct Language {
    /// What people write after the three backticks.
    names: &'static [&'static str],
    words: &'static str,
    /// What begins a remark that ends with its line.
    line: &'static [&'static str],
    /// What begins and ends a longer one.
    long: &'static [(&'static str, &'static str)],
    quotes: &'static str,
}

const C_LINE: &[&str] = &["//"];
const C_LONG: &[(&str, &str)] = &[("/*", "*/")];

const LANGUAGES: [Language; 16] = [
    Language { names: &["js", "javascript", "ts", "typescript", "jsx", "tsx"], line: C_LINE, long: C_LONG, quotes: "\"'`",
        words: "abstract as async await break case catch class const continue debugger default delete do else enum export extends false finally for from function get if implements import in instanceof interface let new null of private protected public readonly return set static super switch this throw true try type typeof undefined var void while yield boolean number string any never unknown" },
    Language { names: &["rust", "rs"], line: C_LINE, long: C_LONG, quotes: "\"",
        words: "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type union unsafe use where while bool char str u8 u16 u32 u64 usize i8 i16 i32 i64 isize f32 f64 String Vec Option Result Some None Ok Err" },
    Language { names: &["py", "python"], line: &["#"], long: &[], quotes: "\"'",
        words: "and as assert async await break class continue def del elif else except False finally for from global if import in is lambda match None nonlocal not or pass raise return self True try while with yield" },
    Language { names: &["go", "golang"], line: C_LINE, long: C_LONG, quotes: "\"'`",
        words: "break case chan const continue default defer else fallthrough false for func go goto if import interface iota map nil package range return select struct switch true type var bool byte error float32 float64 int int32 int64 rune string uint uint64" },
    Language { names: &["java", "kotlin", "kt", "scala"], line: C_LINE, long: C_LONG, quotes: "\"'",
        words: "abstract assert boolean break byte case catch char class const continue default do double else enum extends false final finally float for fun if implements import in instanceof int interface is long new null object override package private protected public return short static super switch synchronized this throw throws true try val var void volatile when while" },
    Language { names: &["c", "h", "cpp", "c++", "cc", "hpp", "objc"], line: C_LINE, long: C_LONG, quotes: "\"'",
        words: "auto bool break case catch char class const constexpr continue default delete do double else enum explicit extern false float for friend goto if inline int long namespace new nullptr NULL operator private protected public register return short signed sizeof static struct switch template this throw true try typedef typename union unsigned using virtual void volatile while #include #define #if #ifdef #ifndef #endif #else #pragma" },
    Language { names: &["cs", "c#", "csharp"], line: C_LINE, long: C_LONG, quotes: "\"'",
        words: "abstract as async await base bool break byte case catch char class const continue decimal default delegate do double else enum event explicit extern false finally float for foreach get if implicit in int interface internal is lock long namespace new null object operator out override params private protected public readonly record ref return sealed set short static string struct switch this throw true try typeof uint ulong using var virtual void where while yield" },
    Language { names: &["rb", "ruby"], line: &["#"], long: &[("=begin", "=end")], quotes: "\"'",
        words: "alias and begin break case class def defined? do else elsif end ensure false for if in module next nil not or puts raise redo require rescue retry return self super then true undef unless until when while yield" },
    Language { names: &["php"], line: &["//", "#"], long: C_LONG, quotes: "\"'",
        words: "abstract and array as break case catch class clone const continue declare default do echo else elseif extends false final finally fn for foreach function global if implements include instanceof interface isset match namespace new null or print private protected public readonly require return static switch this throw trait true try unset use var while yield" },
    Language { names: &["sh", "bash", "shell", "zsh", "console", "dockerfile", "docker"], line: &["#"], long: &[], quotes: "\"'",
        words: "case cd do done echo elif else esac eval exec exit export fi for function if in local printf read return set shift source sudo test then trap unset until while ADD ARG CMD COPY ENTRYPOINT ENV EXPOSE FROM RUN USER VOLUME WORKDIR" },
    Language { names: &["sql", "psql"], line: &["--"], long: C_LONG, quotes: "'\"",
        words: "add all alter and as asc begin between by case check column commit constraint create cross default delete desc distinct drop else end exists foreign from full group having if in index inner insert into is join key left like limit not null on or order outer primary references returning right rollback select set table then true false union unique update using values view when where with ADD ALL ALTER AND AS ASC BEGIN BETWEEN BY CASE CHECK COLUMN COMMIT CONSTRAINT CREATE CROSS DEFAULT DELETE DESC DISTINCT DROP ELSE END EXISTS FOREIGN FROM FULL GROUP HAVING IF IN INDEX INNER INSERT INTO IS JOIN KEY LEFT LIKE LIMIT NOT NULL ON OR ORDER OUTER PRIMARY REFERENCES RETURNING RIGHT ROLLBACK SELECT SET TABLE THEN UNION UNIQUE UPDATE USING VALUES VIEW WHEN WHERE WITH" },
    Language { names: &["json", "jsonc"], line: C_LINE, long: C_LONG, quotes: "\"", words: "true false null" },
    Language { names: &["yaml", "yml", "toml", "ini", "conf", "nginx"], line: &["#", ";"], long: &[], quotes: "\"'", words: "true false null yes no on off" },
    Language { names: &["css", "scss", "less"], line: &[], long: C_LONG, quotes: "\"'", words: "@import @media @keyframes @supports @font-face @layer !important auto none inherit initial unset block flex grid absolute relative fixed sticky var calc" },
    Language { names: &["html", "xml", "svg", "vue"], line: &[], long: &[("<!--", "-->")], quotes: "\"", words: "<!DOCTYPE html head body div span p a img ul ol li script style link meta title button input form table tr td th section header footer main nav h1 h2 h3 svg path" },
    Language { names: &["lua"], line: &["--"], long: &[("--[[", "]]")], quotes: "\"'", words: "and break do else elseif end false for function goto if in local nil not or repeat return then true until while" },
];

/// The code in pieces of one colour each. None for a language that isn't known, which stays as it is.
pub fn colored<'a>(language: &str, code: &'a str) -> Option<Vec<(Hue, &'a str)>> {
    let named = language.trim().to_lowercase();
    let language = LANGUAGES.iter().find(|language| language.names.contains(&&named[..]))?;
    let in_word = |char: char| char.is_alphanumeric() || char == '_';
    let mut pieces: Vec<(Hue, &str)> = Vec::new();
    let (mut at, mut plain) = (0, 0);
    while let Some(next) = code[at..].chars().next() {
        let rest = &code[at..];
        let until = |from: usize, end: &str| rest[from..].find(end).map_or(rest.len(), |found| from + found + end.len());
        let (hue, length) = if let Some((begin, end)) = language.long.iter().find(|(begin, _)| rest.starts_with(begin)) {
            (Hue::Remark, until(begin.len(), end))
        } else if language.line.iter().any(|begin| rest.starts_with(begin)) && (at == 0 || !rest.starts_with(['#', ';']) || code[..at].ends_with(char::is_whitespace)) {
            (Hue::Remark, rest.find('\n').unwrap_or(rest.len()))
        } else if language.quotes.contains(next) {
            (Hue::Text, quoted(rest, next))
        } else if next.is_ascii_digit() {
            (Hue::Number, rest.find(|char: char| !(in_word(char) || char == '.')).unwrap_or(rest.len()))
        } else {
            // A word with what may stand before it, such as `#include` and `@media`.
            let sign = if "#@!<".contains(next) { next.len_utf8() } else { 0 };
            let length = sign + rest[sign..].find(|char: char| !in_word(char)).unwrap_or(rest.len() - sign);
            let word = language.words.split(' ').any(|word| word == &rest[..length]);
            (if word { Hue::Word } else { Hue::Plain }, if length == 0 || (sign > 0 && !word) { next.len_utf8() } else { length })
        };
        if hue != Hue::Plain {
            if plain < at {
                pieces.push((Hue::Plain, &code[plain..at]));
            }
            pieces.push((hue, &code[at..at + length]));
            plain = at + length;
        }
        at += length;
    }
    if plain < code.len() {
        pieces.push((Hue::Plain, &code[plain..]));
    }
    Some(pieces)
}

/// How long the text in quotes is that this begins with. One that isn't closed ends with its line.
fn quoted(rest: &str, quote: char) -> usize {
    let mut escaped = false;
    for (at, char) in rest.char_indices().skip(1) {
        match char {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '\n' if quote != '`' => return at,
            _ if char == quote => return at + char.len_utf8(),
            _ => {}
        }
    }
    rest.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_has_colours() {
        use Hue::{Number, Plain, Remark, Text, Word};
        assert_eq!(colored("rs", "let naps = 3; // many"), Some(vec![(Word, "let"), (Plain, " naps = "), (Number, "3"), (Plain, "; "), (Remark, "// many")]));
        assert_eq!(colored("Python", "print('a\\'b') # hi"), Some(vec![(Plain, "print("), (Text, "'a\\'b'"), (Plain, ") "), (Remark, "# hi")]));
        assert_eq!(colored("bash", "echo $#"), Some(vec![(Word, "echo"), (Plain, " $#")]));
        assert_eq!(colored("c", "#include <a.h>"), Some(vec![(Word, "#include"), (Plain, " <a.h>")]));
        assert_eq!(colored("js", "letter"), Some(vec![(Plain, "letter")]));
        assert_eq!((colored("", "let"), colored("klingon", "let")), (None, None));
    }

    /// Whatever is written, nothing of it is lost and nothing breaks.
    #[test]
    fn nothing_is_lost() {
        let pieces = ["/*", "*/", "\"", "'", "`", "\\", "#", "//", "--", "é", "猫", "\n", " ", "1.5", "let", "<", "@", "!", "--[["];
        let mut seed = 7_usize;
        for language in &LANGUAGES {
            for _ in 0..300 {
                let code: String = (0..12).map(|_| { seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) % 2_147_483_648; pieces[seed / 65_536 % pieces.len()] }).collect();
                let back: String = colored(language.names[0], &code).unwrap_or_default().into_iter().map(|(_, piece)| piece).collect();
                assert_eq!(back, code);
            }
        }
    }
}
