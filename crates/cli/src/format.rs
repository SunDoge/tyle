//! Format only whitespace. Re-lex the result before offering a replacement.
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use tyle_compiler::{
    MAX_BYTES,
    docs::{self, Comment},
};
use tyle_vm::Span;

fn tokens(s: &str) -> Result<(Vec<Span>, Vec<Comment>), String> {
    docs::lex(s).map_err(|e| e.to_string())
}
fn generic_pairs(t: &[&str]) -> Vec<bool> {
    let mut pairs = vec![false; t.len()];
    let mut stack = vec![];
    for (i, &word) in t.iter().enumerate() {
        match word {
            "<" => stack.push(i),
            ">" => {
                if let Some(j) = stack.pop() {
                    pairs[i] = true;
                    pairs[j] = true;
                }
            }
            "&" if i > 0 && matches!(t[i - 1], "<" | "," | "(" | "->" | "&") => {}
            ";" | "{" | "}" | "=" | "==" | "!=" | "=>" | "&" | "|" | "|>" => stack.clear(),
            _ => {}
        }
    }
    pairs
}
fn word(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '\'')
}
#[derive(Default)]
struct Writer {
    out: String,
    indent: usize,
    newline: bool,
}
impl Writer {
    fn put(&mut self, text: &str, space: bool, blank: bool) {
        if !self.out.is_empty() {
            if self.newline {
                self.out.push('\n');
                if blank {
                    self.out.push('\n')
                }
                for _ in 0..self.indent {
                    self.out.push_str("    ")
                }
            } else if space {
                self.out.push(' ')
            }
        }
        self.out.push_str(text);
        self.newline = false;
    }
    fn gap(&mut self, src: &str, mut last: usize, end: usize, pending: &mut &[Comment]) -> bool {
        while let Some((&c, rest)) = pending.split_first() {
            if c.start >= end {
                break;
            }
            *pending = rest;
            if c.in_interpolation {
                continue;
            }
            let before = &src[last..c.start];
            self.newline = before.contains('\n');
            let raw = &src[c.start..c.end];
            self.put(
                raw.trim_end_matches('\r'),
                true,
                before.matches('\n').count() > 1,
            );
            last = c.end;
            self.newline = c.is_line()
                || src.as_bytes()[last..end]
                    .iter()
                    .take_while(|b| b.is_ascii_whitespace())
                    .any(|&b| b == b'\n');
        }
        src[last..end].matches('\n').count() > 1
    }
}
pub fn format(s: &str) -> Result<String, String> {
    let (spans, comments) = tokens(s)?;
    let mut pending = comments.as_slice();
    let t: Vec<_> = spans.iter().map(|p| &s[p.start..p.end]).collect();
    let generic = generic_pairs(&t);
    let mut w = Writer::default();
    let mut stack = Vec::new();
    let mut last = 0;
    let mut prev = "";
    let mut tight = false;
    let mut angles = 0;
    let mut pipe = false;
    let mut attribute = false;
    for (i, (&cur, p)) in t.iter().zip(&spans).enumerate() {
        let blank = w.gap(s, last, p.start, &mut pending);
        let next = t.get(i + 1).copied().unwrap_or("");
        let mut space = !tight
            && !matches!(
                cur,
                ";" | "," | ":" | "." | "::" | ".." | "..=" | "?" | ")" | "]"
            )
            && !matches!(prev, "." | "::" | ".." | "..=" | "(" | "[" | "#")
            && !(cur == "("
                && (word(prev)
                    && !matches!(
                        prev,
                        "if" | "while"
                            | "return"
                            | "match"
                            | "in"
                            | "let"
                            | "else"
                            | "break"
                            | "mut"
                    )
                    || matches!(prev, ")" | ">" | "?")))
            && !(generic[i] || cur == "|" && pipe);
        // Operator pairs are separate tokens so nested generic types and
        // zero-parameter lambdas can still consume single angle/pipe tokens.
        let joined = i > 0
            && last == p.start
            && matches!(
                (prev, cur),
                ("<" | ">", "=")
                    | ("<", "<")
                    | (">", ">")
                    | ("&", "&")
                    | ("|", "|")
                    | ("+" | "-" | "*" | "/" | "%" | "&" | "|" | "^", "=")
            );
        if joined {
            space = false;
        }
        if cur == "."
            && matches!(
                prev,
                "return" | "break" | "=" | "=>" | "," | ":" | "{" | "else"
            )
        {
            space = true;
        }
        if matches!(cur, "}" | ")" | "]") {
            let Some((open, multi, attr)) = stack.pop() else {
                return Err("unbalanced delimiter".into());
            };
            if !matches!((open, cur), ("{", "}") | ("(", ")") | ("[", "]")) {
                return Err("mismatched delimiter".into());
            }
            if multi {
                w.indent -= 1;
                w.newline = true;
            }
            if prev == "{" {
                space = false;
            }
            attribute = attr;
        }
        // A variant expression may start a new statement immediately after a block.
        if prev == "}" && cur == "." && s[last..p.start].contains('\n') {
            w.newline = true;
        }
        if prev == "}"
            && !matches!(
                cur,
                "else"
                    | "|>"
                    | ";"
                    | ","
                    | "."
                    | "?"
                    | ")"
                    | "]"
                    | "="
                    | "=="
                    | "!="
                    | "+"
                    | "-"
                    | "*"
                    | "/"
                    | "<"
                    | "=>"
                    | "{"
                    | "in"
                    | ":"
            )
        {
            w.newline = true;
        }
        if prev == "]"
            && attribute
            && (stack.is_empty()
                || matches!(cur, "#" | "fn" | "pub") && stack.last().is_some_and(|s| s.0 == "{"))
        {
            w.newline = true;
        }
        if w.out.len() > MAX_BYTES {
            return Err("formatted file too large".into());
        }
        let continuation = cur == "|>" && s[last..p.start].contains('\n');
        if continuation {
            w.newline = true;
            w.indent += 1;
        }
        w.put(cur, space, blank);
        if continuation {
            w.indent -= 1;
        }
        tight = matches!(cur, "!" | "~")
            || generic[i] && cur == "<"
            || tight && prev == "&" && cur == "&"
            || matches!(cur, "-" | "&")
                && !(prev == "*" && i >= 2 && t[i - 2] == ".")
                && !joined
                && prev != "."
                && next != "="
                && !(word(prev) && !matches!(prev, "return" | "break" | "in")
                    || matches!(prev, ")" | "}" | "]" | "?"));
        if generic[i] {
            if cur == "<" { angles += 1 } else { angles -= 1 }
        }
        if cur == "|"
            && (pipe
                || matches!(prev, "[" | "]" | "(" | "," | "=" | "return" | "=>" | "{")
                || prev == ")" && next != "|")
        {
            pipe = !pipe;
            tight = pipe
        }
        if matches!(cur, "{" | "(" | "[") {
            let gap = &s[p.end..spans.get(i + 1).map_or(s.len(), |p| p.start)];
            let fields = matches!(t.get(i + 2), Some(&":" | &",")) && word(next);
            let multi = gap.contains('\n') || cur == "{" && next != "}" && !fields;
            if stack.len() >= 128 {
                return Err("format nesting limit".into());
            }
            stack.push((cur, multi, prev == "#"));
            if multi {
                w.indent += 1;
                w.newline = true
            }
        }
        if cur == ";"
            || cur == ","
                && angles == 0
                && stack.last().is_some_and(|&(_, multi, _)| multi)
                && !pipe
        {
            w.newline = true;
        }
        if cur == "}" && stack.is_empty() && !matches!(next, ";" | ",") {
            w.newline = true
        }
        prev = cur;
        last = p.end;
    }
    if !stack.is_empty() {
        return Err("unbalanced delimiter".into());
    }
    w.gap(s, last, s.len(), &mut pending);
    if !w.out.is_empty() {
        w.out.push('\n')
    }
    let (after, kept) = tokens(&w.out)?;
    if !comments
        .iter()
        .map(|c| s[c.start..c.end].trim_end_matches('\r'))
        .eq(kept.iter().map(|c| &w.out[c.start..c.end]))
    {
        return Err("refusing a comment-changing edit".into());
    }
    if !t
        .iter()
        .copied()
        .eq(after.iter().map(|p| &w.out[p.start..p.end]))
    {
        return Err("refusing a token-changing edit".into());
    }
    Ok(w.out)
}

fn update(path: &Path, check: bool) -> Result<bool, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("expected regular file".into());
    }
    let bytes = tyle_build::package::read_file(path, MAX_BYTES)?;
    let src = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
    let result = format(src)?;
    if result == src {
        return Ok(false);
    }
    if !check {
        let tmp = path.with_extension(format!("tyl.{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&tmp).map_err(|e| e.to_string())?;
        let write = || -> std::io::Result<()> {
            file.write_all(result.as_bytes())?;
            file.set_permissions(meta.permissions())?;
            file.sync_all()?;
            drop(file);
            if tyle_build::package::read_file(path, MAX_BYTES).map_err(std::io::Error::other)?
                != bytes
            {
                return Err(std::io::Error::other("source changed"));
            }
            fs::rename(&tmp, path)
        };
        if let Err(e) = write() {
            let _ = fs::remove_file(&tmp);
            return Err(e.to_string());
        }
    }
    Ok(true)
}
fn stdin(check: bool) -> Result<bool, String> {
    let mut source = String::new();
    std::io::stdin()
        .lock()
        .take(MAX_BYTES as u64 + 1)
        .read_to_string(&mut source)
        .map_err(|e| e.to_string())?;
    let formatted = format(&source)?;
    if check {
        return Ok(formatted == source);
    }
    std::io::stdout()
        .lock()
        .write_all(formatted.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn command(check: bool, mut paths: Vec<PathBuf>) -> ExitCode {
    if paths.iter().any(|p| p == Path::new("-")) {
        if paths.len() != 1 {
            eprintln!("E400 stdin cannot be combined with file paths");
            return ExitCode::from(3);
        }
        return match stdin(check) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("stdin: E404 {e}");
                ExitCode::FAILURE
            }
        };
    }
    if paths.is_empty() {
        paths.push(".".into())
    }
    let mut files = std::collections::BTreeSet::new();
    let mut failed = false;
    for path in paths {
        if path.is_dir() {
            let entries = fs::read_dir(&path)
                .and_then(|entries| entries.collect::<std::io::Result<Vec<_>>>());
            match entries {
                Ok(items) => files.extend(
                    items
                        .into_iter()
                        .map(|e| e.path())
                        .filter(|p| p.extension().is_some_and(|e| e == "tyl")),
                ),
                Err(e) => {
                    eprintln!("{}: E003 {e}", path.display());
                    failed = true
                }
            }
        } else {
            files.insert(path);
        }
    }
    for path in files {
        match update(&path, check) {
            Ok(true) => {
                println!("{}", path.display());
                failed |= check;
            }
            Ok(false) => {}
            Err(e) => {
                eprintln!("{}: E404 {e}", path.display());
                failed = true;
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn turbofish_preserves_nested_type_arguments() {
        let src = "fn main()->bool{let v:Vec<Option<i64>>=Vec :: < Option<i64> > (Option :: < i64 > :: Some(1));v.len()<2}";
        let out = format(src).unwrap();
        assert!(
            out.contains("Vec::<Option<i64>>(Option::<i64>::Some(1))"),
            "{out}"
        );
        assert_eq!(format(&out).unwrap(), out);
        tyle_compiler::compile(out.as_bytes()).unwrap();
    }
    #[test]
    fn operators_remain_adjacent() {
        let src = "fn main()->i64{let mut n=1;n<<=2;n|=3;if !false&&n>=2||n<=1{n+=1;}n>>1}";
        let out = format(src).unwrap();
        for op in ["<<=", "|=", "&&", ">=", "||", "<=", "+=", ">>", "!false"] {
            assert!(out.contains(op), "{out}");
        }
        assert_eq!(format(&out).unwrap(), out);
        tyle_compiler::compile(out.as_bytes()).unwrap();
    }
    #[test]
    fn reference_operators_keep_their_precedence() {
        let src =
            "fn main()->i64{let mut x=3;let p:&mut i64 = &mut x;p.*+=1;p.* *=2;(p.* & 7) * p.*}";
        let out = format(src).unwrap();
        for op in ["&mut x", "p.* += 1", "p.* *= 2", "(p.* & 7) * p.*"] {
            assert!(out.contains(op), "{out}");
        }
        assert_eq!(format(&out).unwrap(), out);
        tyle_compiler::compile(out.as_bytes()).unwrap();
    }
    #[test]
    fn reference_types_inside_generics_and_receivers() {
        let src = "struct S{x:i64}impl S{fn bump(&mut self){self.x+=1;}fn view(&self)->&i64{&self.x}}fn f(xs:Vec<&mut S>,p:&&i64)->bool{true&&false}";
        let out = format(src).unwrap();
        for pattern in [
            "&mut self",
            "&self",
            "Vec<&mut S>",
            "&&i64",
            "true && false",
        ] {
            assert!(out.contains(pattern), "{out}");
        }
        assert_eq!(format(&out).unwrap(), out);
        tyle_compiler::compile(out.as_bytes()).unwrap();
    }
    #[test]
    fn pipeline_spacing_and_continuation() {
        let src = "fn inc(n:i64)->i64{n+1}fn main()->i64{1|2|>inc()\n|>inc()}";
        let out = format(src).unwrap();
        assert!(out.contains("1 | 2 |> inc()\n        |> inc()"), "{out}");
        assert_eq!(format(&out).unwrap(), out);
        tyle_compiler::compile(out.as_bytes()).unwrap();
    }
}

#[test]
fn preserves_comments_including_nested_and_interpolated_blocks() {
    let src = "//! module\r\n/** API\n * docs\n */\nfn main()->i64{let x=4;/* hi /* nested */ */let s=\"${x/* expr */}\"; x/ /* mid */ 2}// end\n";
    let out = format(src).unwrap();
    assert_eq!(format(&out).unwrap(), out);
    assert!(out.contains("/* hi /* nested */ */"));
    tyle_compiler::compile(out.as_bytes()).unwrap();
}
