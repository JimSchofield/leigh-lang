use std::ops::Range;

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    // keywords
    Node,
    List,
    Fn,
    If,
    Else,
    Return,
    True,
    False,

    // (primitive types used to be lexer keywords; now they're just identifiers
    // resolved at parse/typecheck time. Kept here as variants only because of
    // existing match arms — the lexer no longer produces them.)
    Integer,
    Float,
    Bool,
    StringTy,

    // identifiers / literals
    Ident(String),
    IntLit(i64),
    FloatLit(f64),
    StringLit(String),

    // punctuation
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LAngle,
    RAngle,
    Colon,
    Comma,
    Dot,
    Arrow,
    Eq,
    EqEq,
    NotEq,
    Lt,
    Lte,
    Gt,
    Gte,
    Plus,
    Minus,
    Star,
    Slash,
    Underscore3,
}

pub type Span = Range<usize>;

#[derive(Debug, Clone)]
pub struct Spanned {
    pub tok: Token,
    pub span: Span,
}

pub fn lex(src: &str) -> Result<Vec<Spanned>, String> {
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        let c = bytes[i];

        // whitespace
        if c == b' ' || c == b'\t' || c == b'\n' || c == b'\r' {
            i += 1;
            continue;
        }

        // line comment // ...
        if c == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // string literal
        if c == b'"' {
            let start = i;
            i += 1;
            let mut s = String::new();
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    let esc = bytes[i + 1];
                    let ch = match esc {
                        b'n' => '\n',
                        b't' => '\t',
                        b'r' => '\r',
                        b'\\' => '\\',
                        b'"' => '"',
                        other => return Err(format!("unknown escape \\{}", other as char)),
                    };
                    s.push(ch);
                    i += 2;
                } else {
                    s.push(bytes[i] as char);
                    i += 1;
                }
            }
            if i >= bytes.len() {
                return Err("unterminated string literal".into());
            }
            i += 1; // closing "
            out.push(Spanned {
                tok: Token::StringLit(s),
                span: start..i,
            });
            continue;
        }

        // numbers
        if c.is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'.' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let s = &src[start..i];
                let v: f64 = s.parse().map_err(|e| format!("bad float {s}: {e}"))?;
                out.push(Spanned {
                    tok: Token::FloatLit(v),
                    span: start..i,
                });
            } else {
                let s = &src[start..i];
                let v: i64 = s.parse().map_err(|e| format!("bad int {s}: {e}"))?;
                out.push(Spanned {
                    tok: Token::IntLit(v),
                    span: start..i,
                });
            }
            continue;
        }

        // identifier or keyword
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let s = &src[start..i];
            let tok = match s {
                "node" => Token::Node,
                "list" => Token::List,
                "fn" => Token::Fn,
                "if" => Token::If,
                "else" => Token::Else,
                "return" => Token::Return,
                "true" => Token::True,
                "false" => Token::False,
                "___" => Token::Underscore3,
                _ => Token::Ident(s.to_string()),
            };
            out.push(Spanned {
                tok,
                span: start..i,
            });
            continue;
        }

        // punctuation
        let start = i;
        let two = if i + 1 < bytes.len() {
            Some((bytes[i], bytes[i + 1]))
        } else {
            None
        };

        if let Some((a, b)) = two {
            let pair = match (a, b) {
                (b'-', b'>') => Some(Token::Arrow),
                (b'=', b'=') => Some(Token::EqEq),
                (b'!', b'=') => Some(Token::NotEq),
                (b'<', b'=') => Some(Token::Lte),
                (b'>', b'=') => Some(Token::Gte),
                _ => None,
            };
            if let Some(t) = pair {
                i += 2;
                out.push(Spanned {
                    tok: t,
                    span: start..i,
                });
                continue;
            }
        }

        let single = match c {
            b'{' => Token::LBrace,
            b'}' => Token::RBrace,
            b'(' => Token::LParen,
            b')' => Token::RParen,
            b'[' => Token::LBracket,
            b']' => Token::RBracket,
            b'<' => Token::Lt,
            b'>' => Token::Gt,
            b':' => Token::Colon,
            b',' => Token::Comma,
            b'.' => Token::Dot,
            b'=' => Token::Eq,
            b'+' => Token::Plus,
            b'-' => Token::Minus,
            b'*' => Token::Star,
            b'/' => Token::Slash,
            other => return Err(format!("unexpected character: {:?}", other as char)),
        };
        i += 1;
        out.push(Spanned {
            tok: single,
            span: start..i,
        });
    }

    Ok(out)
}

// Heuristic: list types use angle brackets `list X<T>`, but `<` and `>` are also comparison
// operators. We disambiguate at parse time by context (after `list NAME` we expect `<`).
// The lexer emits Lt/Gt; the parser reinterprets when needed.
