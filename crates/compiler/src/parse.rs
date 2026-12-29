mod attribute;
mod cases;
mod debug;
mod interpolation;
mod number;
pub(crate) mod project;
mod template;
use attribute::Attribute;
mod expand;
mod stage;
use super::*;

const DEPTH: usize = 48;
const MAX_TOKENS: usize = 131072;
#[derive(Clone, Copy)]
pub struct Token<'a> {
    pub text: &'a str,
    pub span: Span,
    pub(crate) public: bool,
    assertion: Option<&'a [Token<'a>]>,
    pub(crate) validates: bool,
    pub(crate) attribute: Option<Attribute>,
    pub(crate) protected: bool,
    pub(crate) local_only: bool,
    pub type_parameter: bool,
}
// The lexer cannot produce '$'. A package-local lookup may never fall
// through to an unqualified entry function with the same spelling.
pub(crate) const LOCAL_PREFIX: &str = "local$";
pub(crate) fn local_name(name: &str) -> &str {
    name.strip_prefix(LOCAL_PREFIX).unwrap_or(name)
}

fn type_turbofish(span: Span) -> Diagnostic {
    diag("E272", "use <T> instead of ::<T> in a type", span)
}

impl<'a> Token<'a> {
    fn in_type(self) -> Result<Self> {
        if self.attribute == Some(Attribute::GenericType { explicit: true }) {
            return Err(type_turbofish(self.span));
        }
        Ok(self)
    }
    pub(super) fn new(text: &'a str, span: Span) -> Self {
        Self {
            text,
            span,
            public: false,
            assertion: None,
            validates: false,
            attribute: None,
            protected: false,
            local_only: false,
            type_parameter: false,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Annotation {
    pub ty: Type,
    pub exact: Option<Type>,
}
pub struct Callback<'a> {
    pub trailing: bool,
    pub name: Token<'a>,
    pub inputs: Vec<Annotation>,
    pub result: Annotation,
}
// A direct &name records None. Method calls record the method name so
// lowering only promotes receivers whose signature requires a reference.
pub type ReceiverPath<'a> = Vec<Option<&'a str>>;
type ReceiverUse<'a> = Option<(&'a str, ReceiverPath<'a>)>;
pub type AddressUses<'a> =
    std::collections::BTreeMap<&'a str, std::collections::BTreeSet<ReceiverUse<'a>>>;
pub struct Decl<'a> {
    #[cfg(feature = "incremental")]
    pub(crate) cache_key: Option<lower::incremental::Key>,
    pub extension: Option<u16>,
    pub name: Token<'a>,
    pub params: Vec<(Token<'a>, Annotation)>,
    pub defaults: std::collections::BTreeMap<usize, Expr<'a>>,
    pub result: Annotation,
    pub test: bool,
    pub ignored: bool,
    pub case: bool,
    pub imported: bool,
    pub addressed: AddressUses<'a>,
    /// Locally writable value parameters.
    pub mutable_params: Vec<usize>,
    pub no_suspend: bool,
    pub suspend: bool,
    pub pure: bool,
    pub uses_blocks: bool,
    pub escaping_trailing: bool,
    pub callback: Option<Callback<'a>>,
    pub body: Vec<Stmt<'a>>,
}
pub struct Stmt<'a> {
    pub span: Span,
    pub kind: Statement<'a>,
}
pub enum Statement<'a> {
    Block(Vec<Stmt<'a>>),
    Const(Token<'a>, Option<Annotation>, Expr<'a>),
    Bind(bool, Token<'a>, Option<Annotation>, Expr<'a>),
    Destructure(Box<Expr<'a>>, Box<Expr<'a>>, Option<Vec<Stmt<'a>>>),
    Assign(Token<'a>, Expr<'a>),
    DerefAssign(Box<Expr<'a>>, Option<Infix>, Expr<'a>),
    FieldAssign(Box<Expr<'a>>, Token<'a>, Option<Infix>, Expr<'a>),
    Defer(Expr<'a>),
    Start(Token<'a>, Option<Type>, Expr<'a>),
    Spawn(Expr<'a>),
    Exchange(bool, Token<'a>, Type, Option<Expr<'a>>),
    Yield(Option<Expr<'a>>),
    Return(Expr<'a>),
    Tail(Expr<'a>),
    VoidCall(Expr<'a>),
    ReturnVoid,
    Discard(Expr<'a>),
    Break(Option<Token<'a>>, Option<Expr<'a>>),
    Continue(Option<Token<'a>>),
    If(Expr<'a>, Vec<Stmt<'a>>, Vec<Stmt<'a>>),
    Loop(Option<Token<'a>>, Option<Expr<'a>>, Vec<Stmt<'a>>),
    For(Option<Token<'a>>, Vec<Token<'a>>, Expr<'a>, Vec<Stmt<'a>>),
}
impl Expr<'_> {
    /// Type synthesized during lowering. Syntax-only nodes such as patterns
    /// and ranges need not have a runtime value.
    pub fn ty(&self) -> Option<Type> {
        self.inferred.get()
    }
}
pub struct Expr<'a> {
    pub(super) inferred: std::cell::Cell<Option<Type>>,
    pub span: Span,
    pub kind: Expression<'a>,
    height: usize,
}

impl<'a> Expr<'a> {
    // In .{key: value}, a bare identifier is a field label for structs
    // and a lexical lookup for maps. Resolve that ambiguity during lowering.
    pub(super) fn map_key(label: Option<Token<'a>>, value: &Self) -> Result<Self> {
        let key = label.ok_or_else(|| syntax(value.span))?;
        if key.span == value.span {
            return Err(diag("E100", "expected key: value in map literal", key.span));
        }
        Ok(Self {
            inferred: Default::default(),
            span: key.span,
            kind: Expression::Name(key.text),
            height: 1,
        })
    }

    pub(super) fn receiver_path(&self) -> Option<(&'a str, ReceiverPath<'a>)> {
        let mut expr = self;
        let mut path = Vec::new();
        loop {
            match &expr.kind {
                Expression::Name(name) => return Some((local_name(name), path)),
                Expression::Field(base, field) => {
                    path.push(Some(field.text));
                    expr = base;
                }
                Expression::Method(base, n, _) if n.text == "[]" => {
                    path.push(None);
                    expr = base;
                }
                _ => return None,
            }
        }
    }
    fn is_block_call(&self) -> bool {
        matches!(
            self.kind,
            Expression::Trailing(..) | Expression::MethodTrailing(..)
        )
    }
}

pub struct Arm<'a> {
    pub pattern: Expr<'a>,
    pub guard: Option<Expr<'a>>,
    pub result: Expr<'a>,
}
pub type Fields<'a> = Vec<(Option<Token<'a>>, Expr<'a>)>;
pub struct ClosureExpr<'a> {
    pub captures: Vec<(Token<'a>, Expr<'a>)>,
    pub params: Vec<(Token<'a>, Option<Annotation>)>,
    pub body: Vec<Stmt<'a>>,
}
pub struct SelectArm<'a> {
    pub input: Option<(Token<'a>, Expr<'a>)>,
    pub body: Vec<Stmt<'a>>,
    pub span: Span,
}
// Keep the uncommon method block out of the recursive parser's expression frames.
pub struct MethodBlock<'a> {
    pub receiver: Expr<'a>,
    pub method: Token<'a>,
    pub args: Vec<Expr<'a>>,
    pub params: Vec<Token<'a>>,
    pub body: Vec<Stmt<'a>>,
}
pub enum Expression<'a> {
    Scope(Vec<Stmt<'a>>),
    Select(Vec<SelectArm<'a>>),
    Address {
        place: Box<Expr<'a>>,
        writable: bool,
    },
    Deref(Box<Expr<'a>>),
    NamedArg(Token<'a>, Box<Expr<'a>>),
    Loop(Option<Token<'a>>, Vec<Stmt<'a>>),
    Literal(Value),
    Number(number::Number<'a>),
    Data(Type, Box<[u8]>),
    Field(Box<Expr<'a>>, Token<'a>),
    Trailing(&'a str, Vec<Expr<'a>>, Vec<Token<'a>>, Vec<Stmt<'a>>),
    Lambda(Vec<Token<'a>>, Vec<Stmt<'a>>),
    Closure(ClosureExpr<'a>),
    Invoke(Box<Expr<'a>>, Vec<Expr<'a>>),
    EscapingTrailing(&'a str, Vec<Expr<'a>>),
    Method(Box<Expr<'a>>, Token<'a>, Vec<Expr<'a>>),
    MethodTrailing(Box<MethodBlock<'a>>),
    Range(Box<Expr<'a>>, Box<Expr<'a>>, bool),
    Try(Box<Expr<'a>>),
    TryBlock(Vec<Stmt<'a>>, Box<Expr<'a>>),
    Conditional(Box<Expr<'a>>, Vec<Stmt<'a>>, Vec<Stmt<'a>>),
    Name(&'a str),
    Spread(Box<Expr<'a>>),
    Array(Vec<Expr<'a>>, Option<Token<'a>>),
    Tuple(Vec<Expr<'a>>),
    Construct(Option<Type>, Token<'a>, Shape, Fields<'a>, bool),
    Update(Type, Token<'a>, Fields<'a>, Box<Expr<'a>>),
    Record(Fields<'a>, Option<Box<Expr<'a>>>),
    MapLiteral(Option<Type>, Vec<(Option<Expr<'a>>, Expr<'a>)>),
    Match(Box<Expr<'a>>, Vec<Arm<'a>>),
    Call(&'a str, Vec<Expr<'a>>),
    Neg(Box<Expr<'a>>),
    Not(bool, Box<Expr<'a>>),
    Binary(Infix, Box<Expr<'a>>, Box<Expr<'a>>),
}

#[derive(Clone, Copy)]
pub enum Infix {
    Basic(Bin),
    Gt,
    Le,
    Ge,
    Logical { or: bool },
    Integer(Library),
}
const PREFIX: u8 = 11;

// Pairs are recognized in expression context only. Nested generic closers
// and the two pipes of a zero-argument closure remain separate tokens.
fn infix(tokens: &[Token]) -> Option<(u8, Infix, usize)> {
    use Infix::*;
    let t = tokens.first()?;
    let next = tokens
        .get(1)
        .filter(|u| u.span.start == t.span.end)
        .map(|u| u.text);
    Some(match (t.text, next) {
        ("|", Some("|")) => (1, Logical { or: true }, 2),
        ("&", Some("&")) => (2, Logical { or: false }, 2),
        ("==", _) => (3, Basic(Bin::Eq), 1),
        ("!=", _) => (3, Basic(Bin::Ne), 1),
        ("<", Some("<")) => (8, Integer(Library::Shl), 2),
        (">", Some(">")) => (8, Integer(Library::Shr), 2),
        ("<", Some("=")) => (4, Le, 2),
        (">", Some("=")) => (4, Ge, 2),
        ("<", _) => (4, Basic(Bin::Lt), 1),
        (">", _) => (4, Gt, 1),
        ("|", _) => (5, Integer(Library::BitOr), 1),
        ("^", _) => (6, Integer(Library::BitXor), 1),
        ("&", _) => (7, Integer(Library::BitAnd), 1),
        ("+", _) => (9, Basic(Bin::Add), 1),
        ("-", _) => (9, Basic(Bin::Sub), 1),
        ("*", _) => (10, Basic(Bin::Mul), 1),
        ("/", _) => (10, Basic(Bin::Div), 1),
        ("%", _) => (10, Integer(Library::Rem), 1),
        _ => return None,
    })
}
fn syntax(s: Span) -> Diagnostic {
    diag("E100", "unexpected token", s)
}
fn ident(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}
pub(super) fn builtin(s: &str) -> Option<Type> {
    match s {
        "bool" => Some(Type::Bool),
        "str" => Some(Type::Str),
        "bytes" => Some(Type::Bytes),
        "atom" => Some(Type::Atom),
        "i8" => Some(Type::I8),
        "i16" => Some(Type::I16),
        "i32" => Some(Type::I32),
        "u8" => Some(Type::U8),
        "u16" => Some(Type::U16),
        "u32" => Some(Type::U32),
        "u64" => Some(Type::U64),
        "f32" => Some(Type::F32),
        "i64" => Some(Type::I64),
        "f64" => Some(Type::F64),
        "type" => Some(Type::Type),
        _ => None,
    }
}
pub(super) fn intrinsic(s: &str) -> bool {
    matches!(
        s,
        "dbg"
            | "implements"
            | "type_info"
            | "type_of"
            | "Type"
            | "Tuple"
            | "Array"
            | "Vec"
            | "Ref"
            | "Map"
    )
}
fn keyword(s: &str) -> bool {
    matches!(
        s,
        "match"
            | "interface"
            | "impl"
            | "defer"
            | "spawn"
            | "yield"
            | "try"
            | "module"
            | "import"
            | "opaque"
            | "pub"
            | "const"
            | "enum"
            | "struct"
            | "if"
            | "else"
            | "while"
            | "loop"
            | "for"
            | "break"
            | "continue"
            | "in"
            | "fn"
            | "let"
            | "mut"
            | "return"
            | "true"
            | "false"
    )
}
/// Lossless source ranges for editor tooling. Keep interpolation inside
/// its string token and recover comments from the gaps between spans.
pub fn source_spans(src: &str) -> Result<Vec<Span>> {
    tooling_spans(src, None)
}
pub(crate) fn tooling_spans(
    src: &str,
    comments: Option<&mut Vec<docs::Comment>>,
) -> Result<Vec<Span>> {
    if src.len() > MAX_BYTES {
        return Err(limit(Span::default()));
    }
    let arena = bumpalo::Bump::new();
    let mut tokens = vec![];
    scan(
        src,
        0,
        Some(&arena),
        0,
        &mut tokens,
        ScanMode {
            raw: true,
            comments,
        },
        None,
    )?;
    Ok(tokens.into_iter().map(|t| t.span).collect())
}
fn lex(src: &str) -> Result<Vec<Token<'_>>> {
    tokenize(src, None)
}
// Normalize after lexing so comments, strings and source offsets stay intact.
// Generic specialization keys and runtime type values use the same canonical names.
fn source_tokens<'a>(
    src: &'a str,
    arena: &'a bumpalo::Bump,
    target: Target,
) -> Result<Vec<Token<'a>>> {
    let mut tokens = tokenize(src, Some(arena))?;
    normalize_widths(&mut tokens, arena, target);
    Ok(tokens)
}
fn normalize_widths<'a>(tokens: &mut [Token<'a>], arena: &'a bumpalo::Bump, target: Target) {
    for t in tokens {
        let name = t.text;
        let numeric = name.as_bytes().first().is_some_and(u8::is_ascii_digit);
        let suffix = if numeric {
            &name[name.find(['i', 'u', 'f']).unwrap_or(name.len())..]
        } else {
            name
        };
        let ty = match suffix {
            "usize" => target.usize_type(),
            "isize" => target.isize_type(),
            _ => continue,
        };
        t.text = if numeric {
            arena.alloc_str(&format!(
                "{}{}",
                &name[..name.len() - suffix.len()],
                ty.name()
            ))
        } else {
            ty.name()
        };
    }
}
fn tokenize<'a>(src: &'a str, arena: Option<&'a bumpalo::Bump>) -> Result<Vec<Token<'a>>> {
    let mut tokens = Vec::new();
    let pos = scan(src, 0, arena, 0, &mut tokens, ScanMode::default(), None)?;
    tokens.push(Token::new(
        "",
        Span {
            start: pos,
            end: pos,
        },
    ));
    Ok(tokens)
}
#[derive(Default)]
struct ScanMode<'a> {
    raw: bool,
    comments: Option<&'a mut Vec<docs::Comment>>,
}

fn scan<'a>(
    src: &'a str,
    mut pos: usize,
    arena: Option<&'a bumpalo::Bump>,
    depth: usize,
    tokens: &mut Vec<Token<'a>>,
    mut mode: ScanMode,
    mut checkpoints: Option<&mut Vec<(usize, usize)>>,
) -> Result<usize> {
    let b = src.as_bytes();
    let mut braces = 0usize;
    while pos < b.len() {
        let start = pos;
        let c = b[pos];
        pos += 1;
        if c.is_ascii_whitespace() {
            continue;
        }
        if c == b'/' && matches!(b.get(pos), Some(b'/' | b'*')) {
            pos = docs::comment_end(src, start)?;
            if let Some(comments) = mode.comments.as_deref_mut() {
                let span = Span { start, end: pos };
                if comments.len() >= MAX_TOKENS {
                    return Err(limit(span));
                }
                comments.push(docs::Comment::new(&src[start..pos], span, depth > 0));
            }
            continue;
        }
        if depth > 0 {
            match c {
                b'}' if braces == 0 => return Ok(start),
                b':' if braces == 0 && b.get(pos) != Some(&b':') => return Ok(start),
                b'{' | b'(' | b'[' => braces += 1,
                b'}' | b')' | b']' => {
                    braces = braces
                        .checked_sub(1)
                        .ok_or_else(|| syntax(Span { start, end: pos }))?
                }
                _ => {}
            }
        }
        if c == b'"'
            && let Some(arena) = arena
        {
            let before = tokens.len();
            pos = interpolation::string(
                arena,
                src,
                start,
                depth,
                tokens,
                mode.comments.as_deref_mut(),
            )?;
            if mode.raw {
                tokens.truncate(before);
                tokens.push(Token::new(&src[start..pos], Span { start, end: pos }));
            }
            continue;
        }
        if c == b'r' && matches!(b.get(pos), Some(b'"' | b'#')) {
            while b.get(pos) == Some(&b'#') {
                pos += 1;
            }
            let hashes = &b[start + 1..pos];
            if hashes.len() > 255 || b.get(pos) != Some(&b'"') {
                return Err(syntax(Span { start, end: pos }));
            }
            pos += 1;
            while pos < b.len() && !(b[pos] == b'"' && b[pos + 1..].starts_with(hashes)) {
                pos += 1;
            }
            if pos == b.len() {
                return Err(diag(
                    "E100",
                    "unterminated raw string",
                    Span { start, end: pos },
                ));
            }
            pos += 1 + hashes.len();
        } else if c == b'"' || c == b'b' && b.get(pos) == Some(&b'"') {
            if c == b'b' {
                pos += 1
            }
            loop {
                if pos >= b.len() {
                    return Err(syntax(Span {
                        start,
                        end: b.len(),
                    }));
                }
                let ch = b[pos];
                pos += 1;
                if ch == b'"' {
                    break;
                }
                if ch == b'\\' {
                    pos += 1
                }
            }
        } else if ident(c) || (c == b'\'' && b.get(pos).is_some_and(|&b| ident(b))) {
            while pos < b.len() && (ident(b[pos]) || b[pos].is_ascii_digit()) {
                pos += 1
            }
            if pos - start > 256 {
                return Err(limit(Span { start, end: pos }));
            }
        } else if c.is_ascii_digit() {
            while pos < b.len() && b[pos].is_ascii_digit() {
                pos += 1
            }
            if tokens.last().is_none_or(|t| t.text != ".")
                && b.get(pos) == Some(&b'.')
                && b.get(pos + 1).is_some_and(u8::is_ascii_digit)
            {
                pos += 1;
                while pos < b.len() && b[pos].is_ascii_digit() {
                    pos += 1
                }
            }
            if matches!(b.get(pos), Some(b'e' | b'E')) {
                pos += 1;
                if matches!(b.get(pos), Some(b'+' | b'-')) {
                    pos += 1
                }
                while pos < b.len() && b[pos].is_ascii_digit() {
                    pos += 1
                }
            }
            while pos < b.len() && (ident(b[pos]) || b[pos].is_ascii_digit()) {
                pos += 1;
            }
        } else if b[start..].starts_with(b"..") {
            pos += 1;
            if b.get(pos) == Some(&b'=') {
                pos += 1;
            }
        } else if matches!(
            b.get(start..start + 2),
            Some(b"|>" | b"=>" | b"->" | b"==" | b"!=" | b"::")
        ) {
            pos += 1
        } else if !b".(){},:;=+-*/<>?|#[]!~%&^".contains(&c) {
            return Err(diag(
                "E101",
                "invalid character",
                Span {
                    start,
                    end: start + src[start..].chars().next().unwrap().len_utf8(),
                },
            ));
        }
        let span = Span { start, end: pos };
        if tokens.len() >= MAX_TOKENS {
            return Err(limit(span));
        }
        tokens.push(Token::new(&src[start..pos], span));
        // Only the outer scanner may checkpoint. A semicolon inside an
        // interpolation cannot be resumed without its enclosing string.
        if matches!(c, b';' | b'}')
            && let Some(points) = &mut checkpoints
        {
            points.push((pos, tokens.len()));
        }
    }
    Ok(pos)
}

struct Parser<'a> {
    fields: std::collections::BTreeMap<(Type, usize, usize), Expr<'a>>,
    equality: std::collections::BTreeMap<Type, Span>,
    tokens: Vec<Token<'a>>,
    pos: usize,
    nodes: usize,
    nested: usize,
    uses_blocks: bool,
    addressed: AddressUses<'a>,
    in_pattern: bool,
    types: Registry,
}
#[derive(Default, Clone)]
pub(crate) struct Locals {
    pub positions: std::collections::BTreeMap<usize, Option<(Span, Type)>>,
    pub bindings: std::collections::BTreeMap<usize, (Span, String)>,
    pub used: std::collections::BTreeSet<usize>,
    pub unreachable: std::collections::BTreeMap<usize, Span>,
}
pub struct Checked<'a> {
    pub struct_extensions: Vec<(u16, Token<'a>)>,
    pub state: Option<Type>,
    pub functions: Vec<Decl<'a>>,
    pub types: Registry,
    pub ir: Box<[Function]>,
    pub locals: Option<Locals>,
}
pub fn module<'a>(
    src: &'a str,
    arena: &'a bumpalo::Bump,
    types: Registry,
    target: Target,
    extensions: Option<&extension::Compiler>,
) -> Result<Checked<'a>> {
    let mut tokens = source_tokens(src, arena, target)?;
    debug::annotate(&mut tokens, src, "<script>", arena)?;
    expand::expand(tokens, types, arena, extensions, Default::default())
}
// Omit spans, whitespace and named-field order from interface identity.
// Keep nested decimals exact until the enclosing record layout is known.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum DefaultIdentity<'a> {
    Scalar(String),
    Decimal(number::Number<'a>),
    Data(Type, Box<[u8]>),
    Unit(Option<Type>, &'a str),
    Empty,
    Record(Vec<(&'a str, DefaultIdentity<'a>)>),
    Map(
        Option<Type>,
        Vec<(DefaultIdentity<'a>, DefaultIdentity<'a>)>,
    ),
}
fn default_identity<'a>(e: &Expr<'a>, ty: Option<Type>) -> Result<DefaultIdentity<'a>> {
    use DefaultIdentity as Key;
    Ok(match &e.kind {
        Expression::Literal(v) => Key::Scalar(format!("{v:?}")),
        Expression::Number(n) if ty.is_some_and(Type::is_numeric) => {
            Key::Scalar(format!("{:?}", n.value(ty, e.span)?))
        }
        Expression::Number(n) => Key::Decimal(*n),
        Expression::Data(t, data) => Key::Data(*t, data.clone()),
        Expression::Construct(owner, v, Shape::Unit, _, false) => Key::Unit(owner.or(ty), v.text),
        Expression::Array(items, None) if items.is_empty() => Key::Empty,
        Expression::MapLiteral(owner, entries) => Key::Map(
            owner.or(ty),
            entries
                .iter()
                .map(|(k, v)| {
                    Ok((
                        default_identity(k.as_ref().ok_or_else(|| syntax(v.span))?, None)?,
                        default_identity(v, None)?,
                    ))
                })
                .collect::<Result<_>>()?,
        ),
        Expression::Record(fields, None) => {
            let mut parts = Vec::with_capacity(fields.len());
            for (name, value) in fields {
                let name = name.ok_or_else(|| syntax(value.span))?;
                parts.push((name.text, default_identity(value, None)?));
            }
            parts.sort_unstable_by_key(|p| p.0);
            Key::Record(parts)
        }
        _ => return Err(syntax(e.span)),
    })
}

// Render the normalized tokens (including defaults and specialized type names)
// once. Reflection never parses or reconstructs a declaration at runtime.
fn method_signature(tokens: &[Token]) -> Result<String> {
    let mut result = String::new();
    let mut prev = "";
    for token in tokens {
        let word = token.text;
        if !matches!(prev, "" | "(" | "[" | "." | "::")
            && !matches!(word, "," | ":" | "(" | ")" | "]" | "::" | "}")
        {
            result.push(' ');
        }
        result.push_str(word);
        if result.len() > MAX_CODE {
            return Err(limit(token.span));
        }
        prev = word;
    }
    Ok(result)
}
fn parse_tokens<'a>(
    tokens: Vec<Token<'a>>,
    types: Registry,
    nodes: &mut usize,
    arena: &'a bumpalo::Bump,
    generics: &mut lower::generic::Generics<'a>,
    constants: &mut Vec<Stmt<'a>>,
) -> Result<(Vec<Decl<'a>>, Registry)> {
    let interfaces = &mut generics.interfaces;
    let mut p = Parser {
        fields: Default::default(),
        equality: Default::default(),
        nested: 0,
        addressed: Default::default(),
        uses_blocks: false,
        in_pattern: false,
        tokens,
        pos: 0,
        nodes: *nodes,
        types,
    };
    let mut out = Vec::new();
    let mut owner = None;
    #[cfg(feature = "incremental")]
    let mut context_start = 0;
    // Equal defaults in independently declared parent interfaces must have
    // the same identity, regardless of source spans or declaration order.
    let mut default_ids = std::collections::BTreeMap::new();
    let mut imported_receivers = Vec::new();
    let mut transfer_checks = Vec::new();
    while !p.peek().text.is_empty() {
        if owner.is_some() && p.eat("}") {
            owner = None;
            continue;
        }
        if owner.is_none() && matches!(p.peek().text, "impl" | "interface") {
            let abstract_method = p.take()?.text == "interface";
            let n = p.name()?;
            let ty = p.types.lookup(n.text).ok_or_else(|| syntax(n.span))?;
            if abstract_method {
                let mut parents = vec![];
                if p.eat(":") {
                    loop {
                        let base = p.name()?;
                        parents.push(p.types.lookup(base.text).ok_or_else(|| syntax(base.span))?);
                        if !p.eat("+") {
                            break;
                        }
                    }
                }
                interfaces.declare(ty, parents, n.span)?;
            } else {
                interfaces.receivers.insert(ty, n.span);
            }
            p.expect("{")?;
            owner = Some((ty, abstract_method));
            continue;
        }
        if owner.is_some() && !matches!(p.peek().text, "fn" | "import") {
            return Err(syntax(p.peek().span));
        }
        if matches!(p.peek().text, "enum" | "struct") {
            p.definition()?;
            continue;
        }
        if p.eat("opaque") {
            let n = p.name()?;
            p.expect(";")?;
            let ty = p.types.lookup(n.text).ok_or_else(|| syntax(n.span))?;
            p.types
                .define(ty, Kind::Opaque)
                .map_err(|m| diag("E210", m, n.span))?;
            continue;
        }
        if owner.is_none() && p.peek().text == "const" {
            let t = p.peek();
            let kind = p.simple_statement(t, 0, false)?;
            constants.push(Stmt {
                span: p.range(t),
                kind,
            });
            continue;
        }
        let method_start = p.pos;
        let marker = p.peek().attribute;
        let imported = p.eat("import");
        p.expect("fn")?;
        let pure = marker == Some(Attribute::Pure);
        let marked = marker == Some(Attribute::Trailing);
        let mut name = p.name()?;
        p.expect("(")?;
        let mut defaults = std::collections::BTreeMap::new();
        let mut default_key = vec![];
        let mut callback = None;
        let mut params = Vec::new();
        let mut mutable_params = vec![];
        // Interface signatures describe only caller-supplied arguments.
        // Concrete methods have one extra input for their receiver.
        let receiver_count = usize::from(matches!(owner, Some((_, false))));
        if matches!(owner, Some((_, true))) && matches!(p.peek().text, "self" | "&" | "mut") {
            return Err(diag(
                "E235",
                "omit the receiver in an interface; declare it on the implementation",
                p.peek().span,
            ));
        }
        if let Some((ty, false)) = owner {
            let by_ref = p.eat("&");
            let writable = by_ref && p.eat("mut");
            let receiver = p.peek();
            p.expect("self")?;
            let annotation = if by_ref {
                if imported {
                    return Err(diag(
                        "E268",
                        "reference receivers require a concrete script method",
                        receiver.span,
                    ));
                }
                let name = lower::generic::canonical(
                    if writable { "&mut" } else { "&" },
                    &[p.types.name(ty)],
                );
                let ty = p.types.lookup(&name).ok_or_else(|| syntax(receiver.span))?;
                Annotation { ty, exact: None }
            } else {
                Annotation { ty, exact: None }
            };
            params.push((receiver, annotation));
            if p.peek().text != ")" {
                p.expect(",")?;
            }
        }
        if !p.eat(")") {
            loop {
                let mutable = p.eat("mut");
                let param = p.name()?;
                if mutable {
                    if imported || matches!(owner, Some((_, true))) || param.attribute.is_some() {
                        return Err(diag(
                            "E268",
                            "mut requires a local parameter with a function body",
                            param.span,
                        ));
                    }
                    mutable_params.push(params.len());
                }
                p.expect(":")?;
                if param.attribute == Some(Attribute::NoEscape) {
                    p.expect("fn")?;
                    p.expect("(")?;
                    let mut inputs = vec![];
                    if !p.eat(")") {
                        loop {
                            if inputs.len() >= MAX_REGS {
                                return Err(limit(param.span));
                            }
                            inputs.push(p.annotation()?);
                            if p.eat(")") {
                                break;
                            }
                            p.expect(",")?;
                        }
                    }
                    p.expect("->")?;
                    callback = Some(Callback {
                        trailing: marked,
                        name: param,
                        inputs,
                        result: p.annotation()?,
                    });
                    p.expect(")")?;
                    break;
                }
                params.push((param, p.annotation()?));
                if p.eat("=") {
                    let value = p.default_value()?;
                    let index = params.len() - 1;
                    if owner.is_some() {
                        let annotation = params[index].1;
                        let key = default_identity(&value, Some(annotation.ty))?;
                        default_key.push((
                            index - receiver_count,
                            annotation.ty,
                            annotation.exact,
                            key,
                        ));
                    }
                    defaults.insert(index, value);
                }
                if params.len() > MAX_REGS {
                    return Err(limit(param.span));
                }
                if p.eat(")") {
                    break;
                }
                p.expect(",")?;
            }
        }
        p.expect("->")?;
        if marked
            && callback.is_none()
            && !params.last().is_some_and(|(_, a)| {
                matches!(
                    p.types.descriptor(a.ty).map(|d| &d.kind),
                    Some(Kind::Closure { .. })
                )
            })
        {
            return Err(diag(
                "E228",
                "#[trailing] fn requires a final callback of type fn(...) -> T",
                name.span,
            ));
        }
        let result = p.annotation()?;
        if marker == Some(Attribute::Sendable) {
            if callback.is_some() {
                return Err(diag("E266", "callbacks are not Sendable", name.span));
            }
            transfer_checks.extend(params.iter().map(|(param, a)| (a.ty, param.span)));
            transfer_checks.push((result.ty, name.span));
        }
        let test = matches!(marker, Some(Attribute::Test { .. }));
        let ignored = matches!(marker, Some(Attribute::Test { ignored: true, .. }));
        let case = matches!(marker, Some(Attribute::Test { case: true, .. }));
        if matches!(marker, Some(Attribute::TestTemplate { .. }))
            && (result.ty != Type::Bool || callback.is_some())
        {
            return Err(diag(
                "E256",
                "parameterized tests must return bool",
                name.span,
            ));
        }
        if test && (!params.is_empty() || callback.is_some() || result.ty != Type::Bool) {
            return Err(diag("E256", "#[test] expects fn() -> bool", name.span));
        }
        if let Some((ty, requirement)) = owner {
            let signature = method_signature(&p.tokens[method_start..p.pos])?;
            p.types
                .add_method(
                    ty,
                    MethodInfo {
                        name: name.text.into(),
                        signature,
                        span: name.span,
                        imported,
                        no_suspend: (imported && marker != Some(Attribute::Suspend))
                            || marker == Some(Attribute::NoSuspend),
                        public: requirement
                            || p.tokens[method_start + usize::from(imported)].public,
                    },
                )
                .map_err(|m| diag("E235", m, name.span))?;
            if imported {
                if requirement || callback.is_some() {
                    return Err(diag(
                        "E235",
                        "imported methods require an immutable opaque receiver",
                        name.span,
                    ));
                }
                imported_receivers.push((ty, name.span));
            }
            if callback.is_some() {
                if requirement || params[0].1.ty != ty {
                    return Err(diag(
                        "E228",
                        "non-escaping method callbacks require a concrete immutable receiver",
                        name.span,
                    ));
                }
            } else {
                let default_id = if defaults.is_empty() {
                    None
                } else {
                    let values = std::mem::take(&mut defaults);
                    Some(*default_ids.entry(default_key).or_insert_with(|| {
                        let id = generics.method_defaults.len();
                        generics.method_defaults.push(
                            values
                                .into_iter()
                                .map(|(i, value)| (i - receiver_count, (params[i].1, value)))
                                .collect(),
                        );
                        id
                    }))
                };
                interfaces.method(
                    ty,
                    requirement,
                    name,
                    &params,
                    result,
                    (
                        (imported && marker != Some(Attribute::Suspend))
                            || marker == Some(Attribute::NoSuspend),
                        default_id,
                    ),
                )?;
            }
            if requirement {
                p.expect(";")?;
                continue;
            }
            name.text = arena.alloc_str(&format!("{}${}", p.types.name(ty), name.text));
        }
        p.uses_blocks = marked || callback.is_some();
        #[cfg(feature = "incremental")]
        let body_start = p.pos;
        let body = if imported {
            p.expect(";")?;
            vec![]
        } else {
            p.block_inner(0, true)?
        };
        #[cfg(feature = "incremental")]
        let cache_key = generics.context.as_mut().map(|context| {
            // Keep the complete declaration environment, excluding ordinary
            // function bodies. Method headers affect structural conformance.
            let end = if callback.is_some() {
                p.pos
            } else if owner.is_some() {
                body_start
            } else {
                method_start
            };
            context.extend_from_slice(&p.tokens[context_start..end]);
            context_start = p.pos;
            lower::incremental::Key::new(&p.tokens[method_start..p.pos], body_start - method_start)
        });
        out.push(Decl {
            #[cfg(feature = "incremental")]
            cache_key,
            extension: if let Some(Attribute::Extension(key)) = marker {
                Some(key)
            } else {
                None
            },
            name,
            params,
            defaults,
            result,
            test,
            ignored,
            case,
            imported,
            addressed: std::mem::take(&mut p.addressed),
            mutable_params,
            no_suspend: marker == Some(Attribute::NoSuspend),
            suspend: marker == Some(Attribute::Suspend),
            pure,
            body,
            uses_blocks: p.uses_blocks,
            escaping_trailing: marked && callback.is_none(),
            callback,
        });
    }
    if owner.is_some() {
        return Err(syntax(p.peek().span));
    }
    // Forward declarations initially have placeholder descriptors.
    for (ty, span) in imported_receivers {
        if !matches!(p.types.descriptor(ty).map(|d| &d.kind), Some(Kind::Opaque)) {
            return Err(diag(
                "E235",
                "imported methods require an opaque receiver",
                span,
            ));
        }
    }
    interfaces.resolve(&mut p.types)?;
    p.types
        .validate()
        .map_err(|m| diag("E210", m, Span::default()))?;
    for (ty, span) in transfer_checks {
        if !p.types.is_sendable(ty) {
            return Err(Diagnostic {
                code: "E266",
                message: format!("{} is not Sendable across isolates", p.types.name(ty)).into(),
                span,
            });
        }
    }
    #[cfg(feature = "incremental")]
    if let Some(context) = generics.context.as_mut() {
        context.extend_from_slice(&p.tokens[context_start..]);
    }
    generics.fields.extend(p.fields);
    generics.equality.extend(p.equality);
    *nodes = p.nodes;
    Ok((out, p.types))
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Token<'a> {
        self.tokens[self.pos]
    }
    fn take(&mut self) -> Result<Token<'a>> {
        let t = self.peek();
        if t.text.is_empty() {
            return Err(syntax(t.span));
        }
        self.pos += 1;
        Ok(t)
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.peek().text == s {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, s: &str) -> Result<()> {
        if self.eat(s) {
            Ok(())
        } else {
            let t = self.peek();
            let actual = if t.text.is_empty() {
                "end of file".into()
            } else {
                format!("`{}`", t.text.chars().take(40).collect::<String>())
            };
            Err(Diagnostic {
                code: "E100",
                message: format!("expected `{s}`, found {actual}").into(),
                span: t.span,
            })
        }
    }
    fn name(&mut self) -> Result<Token<'a>> {
        let t = self.take()?.in_type()?;
        if !ident(t.text.as_bytes()[0]) || t.text.contains('"') || keyword(t.text) {
            return Err(syntax(t.span));
        }
        if builtin(t.text).is_some() || matches!(t.text, "type_of" | "type_info") {
            return Err(diag("E102", "reserved builtin name", t.span));
        }
        Ok(t)
    }
    fn annotation(&mut self) -> Result<Annotation> {
        let token = self.take()?.in_type()?;
        let resolve = |name: &str| {
            builtin(name).or_else(||self.types.lookup(name)).ok_or_else(||diag("E103","expected a declared type, runtime types cannot be used in static annotations",token.span))
        };
        if let Some(name) = token
            .text
            .strip_prefix("Type<")
            .and_then(|s| s.strip_suffix('>'))
        {
            Ok(Annotation {
                ty: Type::Type,
                exact: Some(resolve(name)?),
            })
        } else {
            Ok(Annotation {
                ty: resolve(token.text)?,
                exact: None,
            })
        }
    }
    fn definition(&mut self) -> Result<()> {
        let keyword = self.take()?;
        let is_enum = keyword.text == "enum";
        let name = self.name()?;
        let ty = self
            .types
            .lookup(name.text)
            .ok_or_else(|| syntax(name.span))?;
        if keyword.attribute == Some(Attribute::DeriveEq) {
            self.equality.insert(ty, keyword.span);
        }
        if keyword.validates
            && let Some(n) = keyword.assertion
        {
            self.types.set_validator(ty, n[0].text.into(), keyword.span);
        }
        let kind = if is_enum {
            self.expect("{")?;
            let mut variants = vec![];
            while !self.eat("}") {
                let v = self.name()?;
                variants.push(self.variant(v, ty, Some(variants.len()))?);
                if self.eat("}") {
                    break;
                }
                self.expect(",")?;
            }
            Kind::Enum(variants)
        } else {
            Kind::Struct(self.variant(name, ty, None)?)
        };
        self.types
            .define(ty, kind)
            .map_err(|m| diag("E210", m, name.span))
    }
    fn default_value(&mut self) -> Result<Expr<'a>> {
        fn validate(e: &Expr) -> Result<()> {
            use Expression::*;
            match &e.kind {
                Literal(_) | Number(_) | Data(..) | Construct(_, _, Shape::Unit, _, false) => {
                    Ok(())
                }
                Array(items, None) if items.is_empty() => Ok(()),
                MapLiteral(_, entries) => entries.iter().try_for_each(|(k, v)| {
                    validate(k.as_ref().ok_or_else(|| syntax(v.span))?)?;
                    validate(v)
                }),
                Record(fields, None) => fields.iter().try_for_each(|(_, value)| validate(value)),
                _ => Err(diag(
                    "E263",
                    "expected a literal, empty vector, unit variant or .{...} with constant fields",
                    e.span,
                )),
            }
        }
        let e = self.expr(0, 0)?;
        validate(&e)?;
        Ok(e)
    }
    fn variant(&mut self, v: Token, ty: Type, tag: Option<usize>) -> Result<Variant> {
        let owner = tag.is_none().then_some(ty);
        let mut fields = vec![];
        let shape = if self.eat("(") {
            Shape::Tuple
        } else if self.eat("{") {
            Shape::Named
        } else {
            Shape::Unit
        };
        if shape != Shape::Unit {
            let end = if shape == Shape::Tuple { ")" } else { "}" };
            while !self.eat(end) {
                let rule = if owner.is_some() && shape == Shape::Named && self.peek().text == "#" {
                    Some(self.json_attribute()?)
                } else {
                    None
                };
                let n = if shape == Shape::Named {
                    let n = self.name()?;
                    self.expect(":")?;
                    n.text.to_string()
                } else {
                    fields.len().to_string()
                };
                let a = self.annotation()?;
                if a.exact.is_some() {
                    return Err(syntax(v.span));
                }
                let default = if shape == Shape::Named && self.eat("=") {
                    Some(self.default_value()?)
                } else {
                    None
                };
                if let (Some(t), Some(attr)) = (owner, rule) {
                    self.types.set_json_rule(
                        t,
                        fields.len(),
                        attr.resolve(a.ty, default.as_ref())?,
                    );
                }
                if let Some(value) = default {
                    self.fields
                        .insert((ty, tag.unwrap_or(0), fields.len()), value);
                }
                fields.push((n, a.ty));
                if self.eat(end) {
                    break;
                }
                self.expect(",")?;
            }
        }
        Ok(Variant {
            name: v.text.into(),
            shape,
            fields,
        })
    }
    fn map_entries(
        &mut self,
        ty: Option<Type>,
        prefix: Fields<'a>,
        spread: Option<Expr<'a>>,
        depth: usize,
        height: &mut usize,
    ) -> Result<Expression<'a>> {
        let mut entries = Vec::new();
        for (label, value) in prefix {
            entries.push((Some(Expr::map_key(label, &value)?), value));
        }
        if let Some(base) = spread {
            entries.push((None, base));
        }
        while !self.eat("}") {
            let key = if self.eat("..") {
                None
            } else {
                let key = self.expr(0, depth + 1)?;
                self.expect(":")?;
                Some(key)
            };
            let value = self.expr(0, depth + 1)?;
            *height = (*height).max(1 + key.as_ref().map_or(0, |e| e.height).max(value.height));
            entries.push((key, value));
            if self.eat("}") {
                break;
            }
            self.expect(",")?;
        }
        Ok(Expression::MapLiteral(ty, entries))
    }

    fn construct(
        &mut self,
        ty: Option<Type>,
        v: Token<'a>,
        depth: usize,
        height: &mut usize,
        blocks: bool,
    ) -> Result<Expression<'a>> {
        let shape = if self.eat("(") {
            Shape::Tuple
        } else if blocks && self.eat("{") {
            Shape::Named
        } else {
            Shape::Unit
        };
        let mut fields = vec![];
        let mut rest = false;
        if shape != Shape::Unit {
            let end = if shape == Shape::Tuple { ")" } else { "}" };
            while !self.eat(end) {
                if shape == Shape::Named && self.eat("..") {
                    if !self.in_pattern {
                        let base = self.expr(0, depth + 1)?;
                        *height = (*height).max(1 + base.height);
                        if self.eat(",") && v.text == "." && self.peek().text != "}" {
                            return self.map_entries(None, fields, Some(base), depth, height);
                        }
                        self.expect("}")?;
                        if v.text == "." {
                            return Ok(Expression::Record(fields, Some(Box::new(base))));
                        }
                        let ty = ty
                            .filter(|&ty| {
                                matches!(
                                    self.types.descriptor(ty).map(|d| &d.kind),
                                    Some(Kind::Struct(_))
                                )
                            })
                            .ok_or_else(|| diag("E211", "only structs support ..base", v.span))?;
                        return Ok(Expression::Update(ty, v, fields, Box::new(base)));
                    }
                    rest = true;
                    self.eat(",");
                    self.expect("}")?;
                    break;
                }
                if v.text == "." {
                    let first = self.peek().text;
                    let simple = first.as_bytes().first().is_some_and(|&c| ident(c))
                        && !keyword(first)
                        && self
                            .tokens
                            .get(self.pos + 1)
                            .is_some_and(|t| matches!(t.text, ":" | "," | "}"));
                    if !simple {
                        return self.map_entries(None, fields, None, depth, height);
                    }
                }
                let n = if shape == Shape::Named {
                    Some(self.name()?)
                } else {
                    None
                };
                let e = match n {
                    Some(field) if matches!(self.peek().text, "," | "}") => {
                        self.node(depth + 1)?;
                        Expr {
                            inferred: Default::default(),
                            kind: Expression::Name(field.text),
                            span: field.span,
                            height: 1,
                        }
                    }
                    _ => {
                        if n.is_some() {
                            self.expect(":")?;
                        }
                        self.expr(0, depth + 1)?
                    }
                };
                *height = (*height).max(1 + e.height);
                // In a shorthand initializer only the value is a lexical lookup.
                let label = n.map(|field| Token {
                    text: local_name(field.text),
                    ..field
                });
                fields.push((label, e));
                if self.eat(end) {
                    break;
                }
                self.expect(",")?;
            }
        }
        if v.text == "." {
            return Ok(Expression::Record(fields, None));
        }
        Ok(Expression::Construct(ty, v, shape, fields, rest))
    }
    fn node(&mut self, depth: usize) -> Result<()> {
        if depth + self.nested >= DEPTH || self.nodes == 0 {
            return Err(limit(self.peek().span));
        }
        self.nodes -= 1;
        Ok(())
    }
    fn loop_label(&mut self) -> Result<Option<Token<'a>>> {
        if !self.peek().text.starts_with('\'') {
            return Ok(None);
        }
        let token = self.take()?;
        if keyword(&token.text[1..]) || token.text == "'_" {
            return Err(diag("E227", "invalid loop label", token.span));
        }
        Ok(Some(token))
    }
    fn block(&mut self, depth: usize) -> Result<Vec<Stmt<'a>>> {
        self.block_inner(depth, false)
    }
    // Each nested block retains this frame while parsing its children.
    // Keep loop and select temporaries in their own statement parsers.
    fn block_inner(&mut self, depth: usize, tail: bool) -> Result<Vec<Stmt<'a>>> {
        self.node(depth)?;
        self.expect("{")?;
        let mut out = Vec::new();
        while !self.eat("}") {
            self.node(depth)?;
            let label = self.loop_label()?;
            if let Some(name) = label {
                self.expect(":")?;
                if !matches!(self.peek().text, "loop" | "while" | "for") {
                    return Err(diag("E227", "label must precede a loop", name.span));
                }
            }
            let t = self.peek();
            use Statement::*;
            let kind = match t.text {
                "{" => Block(self.block(depth + 1)?),
                "for" => self.for_statement(depth, label)?,
                "loop" => self.loop_statement(depth, label, tail)?,
                "scope" | "select"
                    if self.tokens.get(self.pos + 1).is_some_and(|t| t.text == "{") =>
                {
                    self.select_statement(depth, tail)?
                }
                "while" => {
                    self.take()?;
                    let cond = self.expression(0, 0, false)?;
                    Loop(label, Some(cond), self.block(depth + 1)?)
                }
                "if" => {
                    self.take()?;
                    match self.conditional(t, depth, false, tail)? {
                        Tail(expr) => {
                            let expr = self.tail(expr, 0, depth, true)?;
                            if tail && self.peek().text == "}" {
                                Tail(expr)
                            } else {
                                return Err(diag("E252", "unused if expression", t.span));
                            }
                        }
                        stmt => stmt,
                    }
                }
                _ => self.simple_statement(t, depth, tail)?,
            };
            out.push(Stmt {
                span: self.range(t),
                kind,
            });
        }
        Ok(out)
    }
    fn for_statement(&mut self, depth: usize, label: Option<Token<'a>>) -> Result<Statement<'a>> {
        use Statement::*;
        self.take()?;
        let names = if self.eat("(") {
            let first = self.name()?;
            self.expect(",")?;
            let second = self.name()?;
            self.expect(")")?;
            vec![first, second]
        } else {
            vec![self.name()?]
        };
        self.expect("in")?;
        let source = self.expression(0, 0, false)?;
        Ok(For(label, names, source, self.block(depth + 1)?))
    }
    fn loop_statement(
        &mut self,
        depth: usize,
        label: Option<Token<'a>>,
        tail: bool,
    ) -> Result<Statement<'a>> {
        use Statement::*;
        let t = self.take()?;
        self.uses_blocks = true;
        let body = self.block(depth + 1)?;
        let expr = self.tail(
            Expr {
                inferred: Default::default(),
                kind: Expression::Loop(label, body),
                height: 1,
                span: self.range(label.unwrap_or(t)),
            },
            0,
            depth,
            true,
        )?;
        Ok(if tail && self.peek().text == "}" {
            Tail(expr)
        } else if let Expression::Loop(label, body) = expr.kind {
            self.eat(";");
            Loop(label, None, body)
        } else {
            self.expect(";")?;
            VoidCall(expr)
        })
    }
    fn select_statement(&mut self, depth: usize, tail: bool) -> Result<Statement<'a>> {
        use Statement::*;
        let expr = self.expr(0, depth)?;
        Ok(if tail && self.peek().text == "}" {
            Tail(expr)
        } else {
            if matches!(expr.kind, Expression::Select(_) | Expression::Scope(_)) {
                self.eat(";");
            } else {
                self.expect(";")?;
            }
            VoidCall(expr)
        })
    }
    fn destructure(&mut self, depth: usize) -> Result<Statement<'a>> {
        let previous = std::mem::replace(&mut self.in_pattern, true);
        let pattern = if self.tokens.get(self.pos + 1).is_some_and(|n| n.text == "(")
            && matches!(self.peek().text, "Some" | "Ok" | "Err")
        {
            let name = self.take()?;
            let mut height = 1;
            let kind = self.construct(None, name, 0, &mut height, true)?;
            Expr {
                inferred: Default::default(),
                kind,
                height,
                span: self.range(name),
            }
        } else {
            self.expr(0, 0)?
        };
        self.in_pattern = previous;
        self.expect("=")?;
        let source = self.expr(0, 0)?;
        let fallback = if self.eat("else") {
            Some(self.block(depth + 1)?)
        } else {
            None
        };
        self.expect(";")?;
        Ok(Statement::Destructure(
            Box::new(pattern),
            Box::new(source),
            fallback,
        ))
    }
    fn assignment_at(&self, pos: usize) -> Option<(Option<Infix>, usize)> {
        let rest = self.tokens.get(pos..)?;
        if rest.first()?.text == "=" {
            return Some((None, 1));
        }
        let (prec, op, n) = infix(rest)?;
        (prec >= 5
            && rest
                .get(n)
                .is_some_and(|t| t.text == "=" && rest[n - 1].span.end == t.span.start))
        .then_some((Some(op), n + 1))
    }
    fn simple_statement(&mut self, t: Token, depth: usize, tail: bool) -> Result<Statement<'a>> {
        use Statement::*;
        let stmt = match t.text {
            "const" => {
                self.take()?;
                let name = self.name()?;
                if name.text == "_" {
                    return Err(syntax(name.span));
                }
                let ty = if self.eat(":") {
                    Some(self.annotation()?)
                } else {
                    None
                };
                self.expect("=")?;
                Const(name, ty, self.expr(0, 0)?)
            }
            "let" => {
                self.take()?;
                if matches!(self.peek().text, "." | "(")
                    || self
                        .tokens
                        .get(self.pos + 1)
                        .is_some_and(|t| matches!(t.text, "{" | "::" | "("))
                {
                    return self.destructure(depth);
                }
                let mutable = self.eat("mut");
                let name = self.name()?;
                let mut handle = None;
                let ty = if self.eat(":") {
                    if let Some(inner) = self
                        .peek()
                        .text
                        .strip_prefix("Task<")
                        .and_then(|v| v.strip_suffix('>'))
                    {
                        let tok = self.take()?.in_type()?;
                        handle = Some(
                            builtin(inner)
                                .or_else(|| self.types.lookup(inner))
                                .ok_or_else(|| syntax(tok.span))?,
                        );
                        None
                    } else {
                        Some(self.annotation()?)
                    }
                } else {
                    None
                };
                self.expect("=")?;
                if handle.is_some() && self.peek().text != "spawn" {
                    return Err(diag(
                        "E259",
                        "Task<T> requires a spawn initializer",
                        name.span,
                    ));
                }
                if self.eat("yield") {
                    let Some(Annotation { ty, exact: None }) = ty.filter(|_| name.text != "_")
                    else {
                        return Err(diag(
                            "E259",
                            "yield reply requires a named binding with an explicit runtime type",
                            name.span,
                        ));
                    };
                    let request = if self.peek().text == ";" {
                        None
                    } else {
                        Some(self.expr(0, 0)?)
                    };
                    self.expect(";")?;
                    return Ok(Exchange(mutable, name, ty, request));
                }
                if self.eat("spawn") {
                    if mutable || ty.is_some() || name.text == "_" {
                        return Err(diag(
                            "E259",
                            "spawn requires an immutable local handle",
                            name.span,
                        ));
                    }
                    let request = self.expr(0, 0)?;
                    self.expect(";")?;
                    return Ok(Start(name, handle, request));
                }
                let value = self.expr(0, 0)?;
                if name.text == "_" {
                    if mutable || ty.is_some() {
                        return Err(syntax(name.span));
                    }
                    Discard(value)
                } else {
                    Bind(mutable, name, ty, value)
                }
            }
            "break" | "continue" => {
                self.take()?;
                let target = self.loop_label()?;
                if t.text == "break" {
                    let value = if self.peek().text == ";" {
                        None
                    } else {
                        Some(self.expr(0, 0)?)
                    };
                    Break(target, value)
                } else {
                    Continue(target)
                }
            }
            "defer" => {
                self.take()?;
                Defer(self.expr(0, 0)?)
            }
            "spawn" => {
                self.take()?;
                Spawn(self.expr(0, 0)?)
            }
            "yield" => {
                self.take()?;
                Yield(if self.peek().text == ";" {
                    None
                } else {
                    Some(self.expr(0, 0)?)
                })
            }
            "return" => {
                self.take()?;
                if self.peek().text == ";" {
                    ReturnVoid
                } else {
                    Return(self.expr(0, 0)?)
                }
            }
            _ if self.assignment_at(self.pos + 1).is_some() => {
                let (op, count) = self.assignment_at(self.pos + 1).unwrap();
                let name = self.name()?;
                self.pos += count;
                let mut value = self.expr(0, 0)?;
                if let Some(op) = op {
                    self.node(value.height)?;
                    let left = Expr {
                        inferred: Default::default(),
                        span: name.span,
                        height: 1,
                        kind: Expression::Name(name.text),
                    };
                    value = Expr {
                        inferred: Default::default(),
                        span: self.range(name),
                        height: value.height + 1,
                        kind: Expression::Binary(op, Box::new(left), Box::new(value)),
                    };
                }
                Assign(name, value)
            }
            _ => {
                let expr = self.expr(0, 0)?;
                if let Some((op, count)) = self.assignment_at(self.pos) {
                    self.uses_blocks = true;
                    self.pos += count;
                    let rhs = self.expr(0, 0)?;
                    self.expect(";")?;
                    // Indexed writes use the same place and single-evaluation
                    // rules as an explicit reference to the element.
                    if let Some((root, path)) = expr.receiver_path()
                        && path.contains(&None)
                    {
                        self.node(depth)?;
                        if expr.height >= DEPTH {
                            return Err(limit(expr.span));
                        }
                        self.addressed.entry(root).or_default().insert(None);
                        let pointer = Expr {
                            inferred: Default::default(),
                            span: expr.span,
                            height: expr.height + 1,
                            kind: Expression::Address {
                                place: Box::new(expr),
                                writable: true,
                            },
                        };
                        return Ok(DerefAssign(Box::new(pointer), op, rhs));
                    }
                    return match expr.kind {
                        Expression::Field(base, name) => Ok(FieldAssign(base, name, op, rhs)),
                        Expression::Deref(base) => Ok(DerefAssign(base, op, rhs)),
                        _ => Err(syntax(expr.span)),
                    };
                }
                if tail && self.peek().text == "}" {
                    return Ok(Tail(expr));
                }
                if expr.is_block_call() && self.tokens[self.pos - 1].text == "}" {
                    self.eat(";");
                } else {
                    self.expect(";")?;
                }
                return Ok(VoidCall(expr));
            }
        };
        self.expect(";")?;
        Ok(stmt)
    }
    // Preserve the ordinary expression grammar across a closing brace,
    // including when an operator starts the next line.
    fn can_continue_tail(&self) -> bool {
        matches!(
            self.peek().text,
            "}" | "?" | "." | "(" | "[" | "|>" | ".." | "..="
        ) || infix(&self.tokens[self.pos..]).is_some()
    }

    fn conditional(
        &mut self,
        t: Token,
        depth: usize,
        required: bool,
        tail: bool,
    ) -> Result<Statement<'a>> {
        let cond = self.expression(0, 0, false)?;
        let mut yes = self.block_inner(depth + 1, true)?;
        let has_else = self.eat("else");
        let mut no = if !has_else {
            vec![]
        } else if self.peek().text == "if" {
            self.node(depth + 1)?;
            let next = self.take()?;
            let kind = self.conditional(next, depth + 1, required, tail)?;
            vec![Stmt {
                kind,
                span: self.range(next),
            }]
        } else {
            self.block_inner(depth + 1, true)?
        };
        // A closing brace alone does not make a block call a branch result
        // when the enclosing if is a statement.
        if !required && (!has_else || !tail || !self.can_continue_tail()) {
            for branch in [&mut yes, &mut no] {
                if let Some(mut last) = branch.pop() {
                    last.kind = match last.kind {
                        Statement::Tail(expr) if expr.is_block_call() => Statement::VoidCall(expr),
                        kind => kind,
                    };
                    branch.push(last);
                }
            }
        }
        let has_value =
            |branch: &[Stmt]| matches!(branch.last().map(|s| &s.kind), Some(Statement::Tail(_)));
        if !required && !has_value(&yes) && !has_value(&no) {
            return Ok(Statement::If(cond, yes, no));
        }
        if !has_else {
            return Err(diag("E252", "if expression requires else", t.span));
        }
        self.uses_blocks = true;
        Ok(Statement::Tail(Expr {
            inferred: Default::default(),
            span: self.range(t),
            height: 1,
            kind: Expression::Conditional(Box::new(cond), yes, no),
        }))
    }
    fn range(&self, t: Token) -> Span {
        Span {
            start: t.span.start,
            end: self.tokens[self.pos - 1].span.end,
        }
    }
    fn lambda_body(&mut self, depth: usize, height: &mut usize) -> Result<Vec<Stmt<'a>>> {
        let body = if self.peek().text == "{" {
            self.nested += depth + 2;
            let body = self.block_inner(0, true)?;
            self.nested -= depth + 2;
            body
        } else {
            let value = self.expr(0, depth + 1)?;
            *height = (*height).max(1 + value.height);
            vec![Stmt {
                span: value.span,
                kind: Statement::Tail(value),
            }]
        };
        Ok(body)
    }
    fn capture_list(&self, start: usize) -> bool {
        let mut level = 1;
        for (i, t) in self.tokens.iter().enumerate().skip(start) {
            match t.text {
                "[" => level += 1,
                "]" => {
                    level -= 1;
                    if level == 0 {
                        return self.tokens.get(i + 1).is_some_and(|x| x.text == "|");
                    }
                }
                _ => {}
            }
        }
        false
    }
    fn closure(&mut self, t: Token, depth: usize, height: &mut usize) -> Result<Expression<'a>> {
        use Expression::*;
        Ok({
            self.uses_blocks = true;
            let mut captures = vec![];
            if !self.eat("]") {
                loop {
                    let name = self.name()?;
                    let expr = if self.eat("=") {
                        self.expr(0, depth + 1)?
                    } else {
                        Expr {
                            inferred: Default::default(),
                            kind: Name(name.text),
                            span: name.span,
                            height: 1,
                        }
                    };
                    *height = (*height).max(1 + expr.height);
                    captures.push((name, expr));
                    if captures.len() > MAX_REGS {
                        return Err(limit(t.span));
                    }
                    if self.eat("]") {
                        break;
                    }
                    self.expect(",")?;
                }
            }
            self.expect("|")?;
            let mut params = vec![];
            if !self.eat("|") {
                loop {
                    let name = self.name()?;
                    let ty = if self.eat(":") {
                        Some(self.annotation()?)
                    } else {
                        None
                    };
                    params.push((name, ty));
                    if params.len() > 15 {
                        return Err(limit(name.span));
                    }
                    if self.eat("|") {
                        break;
                    }
                    self.expect(",")?;
                }
            }
            let body = self.lambda_body(depth, height)?;
            Closure(ClosureExpr {
                captures,
                params,
                body,
            })
        })
    }
    fn select_expr(&mut self) -> Result<Expression<'a>> {
        self.expect("{")?;
        let mut arms = Vec::new();
        let mut fallback = false;
        while !self.eat("}") {
            self.node(0)?;
            let first = self.peek();
            if fallback {
                return Err(diag(
                    "E259",
                    "else must be the final select arm",
                    first.span,
                ));
            }
            let input = if self.eat("else") {
                if arms.is_empty() {
                    return Err(diag("E259", "select requires an operation", first.span));
                }
                fallback = true;
                None
            } else {
                if arms.len() >= MAX_TASKS {
                    return Err(limit(first.span));
                }
                let binding = self.name()?;
                self.expect("=")?;
                Some((binding, self.expr(0, 0)?))
            };
            self.expect("=>")?;
            let t = self.peek();
            let body = if t.text == "{" {
                self.block_inner(0, true)?
            } else {
                let kind = if matches!(t.text, "break" | "continue") {
                    self.take()?;
                    let label = self.loop_label()?;
                    if t.text == "continue" {
                        Statement::Continue(label)
                    } else {
                        Statement::Break(
                            label,
                            if matches!(self.peek().text, "," | "}") {
                                None
                            } else {
                                Some(self.expr(0, 0)?)
                            },
                        )
                    }
                } else {
                    Statement::Tail(self.expr(0, 0)?)
                };
                vec![Stmt {
                    kind,
                    span: self.range(t),
                }]
            };
            arms.push(SelectArm {
                input,
                body,
                span: self.range(first),
            });
            if self.eat("}") {
                break;
            }
            self.expect(",")?;
        }
        if arms.is_empty() {
            return Err(diag(
                "E259",
                "select requires an operation",
                self.peek().span,
            ));
        }
        Ok(Expression::Select(arms))
    }
    fn match_expr(&mut self, depth: usize, height: &mut usize) -> Result<Expression<'a>> {
        use Expression::*;
        Ok({
            let subject = self.expression(0, depth + 1, false)?;
            *height = 1 + subject.height;
            self.expect("{")?;
            let mut arms = vec![];
            while !self.eat("}") {
                self.node(depth + 1)?;
                let previous = std::mem::replace(&mut self.in_pattern, true);
                let pattern = self.expr(0, depth + 1)?;
                self.in_pattern = previous;
                let guard = if self.eat("if") {
                    Some(self.expr(0, depth + 1)?)
                } else {
                    None
                };
                self.expect("=>")?;
                let result = self.expr(0, depth + 1)?;
                *height = (*height)
                    .max(1 + pattern.height)
                    .max(1 + result.height)
                    .max(1 + guard.as_ref().map_or(0, |g| g.height));
                arms.push(Arm {
                    pattern,
                    guard,
                    result,
                });
                if self.eat("}") {
                    break;
                }
                self.expect(",")?;
            }
            Match(Box::new(subject), arms)
        })
    }
    fn expr(&mut self, min: u8, depth: usize) -> Result<Expr<'a>> {
        self.expression(min, depth, true)
    }
    // A top-level brace in a control header always starts its body. Parentheses
    // and argument lists delimit an ordinary expression again.
    fn trailing_block(&self) -> bool {
        if self.peek().text == "{" {
            return true;
        }
        if self.peek().text != "|" {
            return false;
        }
        let mut tokens = self.tokens[self.pos + 1..].iter();
        while let Some(name) = tokens.next() {
            if !name.text.as_bytes().first().is_some_and(|&b| ident(b)) {
                return false;
            }
            match tokens.next().map(|t| t.text) {
                Some("|") => return tokens.next().is_some_and(|t| t.text == "{"),
                Some(",") => {}
                _ => return false,
            }
        }
        false
    }
    fn trailing_lambda(
        &mut self,
        depth: usize,
        span: Span,
    ) -> Result<(Vec<Token<'a>>, Vec<Stmt<'a>>)> {
        let mut params = vec![];
        if self.eat("|") {
            loop {
                if params.len() >= MAX_REGS {
                    return Err(limit(span));
                }
                params.push(self.name()?);
                if self.eat("|") {
                    break;
                }
                self.expect(",")?;
            }
        }
        self.uses_blocks = true;
        self.nested += depth + 2;
        let body = self.block_inner(0, true)?;
        self.nested -= depth + 2;
        Ok((params, body))
    }
    fn identifier_expr(
        &mut self,
        t: Token<'a>,
        depth: usize,
        blocks: bool,
        height: &mut usize,
    ) -> Result<Expression<'a>> {
        use Expression::*;
        let s = t.text;
        if t.attribute == Some(Attribute::GenericType { explicit: false }) {
            return Err(diag(
                "E272",
                "use ::<T> for explicit generic arguments in expressions and patterns",
                t.span,
            ));
        }
        Ok(if self.eat("::") {
            let variant = self.name()?;
            let ty = self
                .types
                .lookup(s)
                .filter(|&ty| {
                    matches!(
                        self.types.descriptor(ty).map(|d| &d.kind),
                        Some(Kind::Enum(_))
                    )
                })
                .ok_or_else(|| diag("E211", "expected enum before ::", t.span))?;
            self.construct(Some(ty), variant, depth, height, blocks)?
        } else if self.eat("(") {
            let mut args = self.arguments(depth, height)?;
            if blocks && self.peek().text == "[" && self.capture_list(self.pos + 1) {
                let arg = self.expression(PREFIX, depth + 1, true)?;
                *height = (*height).max(1 + arg.height);
                args.push(arg);
                EscapingTrailing(s, args)
            } else if blocks && self.trailing_block() {
                let (params, body) = self.trailing_lambda(depth, t.span)?;
                Trailing(s, args, params, body)
            } else {
                Call(s, args)
            }
        } else if blocks && self.peek().text == "{" {
            if let Some(ty) = self.types.lookup(s)
                && matches!(
                    self.types.descriptor(ty).map(|d| &d.kind),
                    Some(Kind::Map(..))
                )
            {
                self.take()?;
                return self.map_entries(Some(ty), vec![], None, depth, height);
            }
            let ty = self
                .types
                .lookup(s)
                .filter(|&ty| {
                    matches!(
                        self.types.descriptor(ty).map(|d| &d.kind),
                        Some(Kind::Struct(_))
                    )
                })
                .ok_or_else(|| {
                    diag(
                        "E228",
                        "expected struct name or () before trailing block",
                        t.span,
                    )
                })?;
            self.construct(Some(ty), t, depth, height, blocks)?
        } else if let Some(ty) = builtin(s).or_else(|| self.types.lookup(s)) {
            Literal(Value::Type(ty))
        } else {
            Name(s)
        })
    }
    // Each recursive expression retains this frame until its operand returns.
    // Keep branch-specific temporaries out of the common debug-build frame.
    fn expression(&mut self, min: u8, depth: usize, blocks: bool) -> Result<Expr<'a>> {
        self.node(depth)?;
        let label = self.loop_label()?;
        if label.is_some() {
            self.expect(":")?;
            if self.peek().text != "loop" {
                return Err(diag("E227", "expected a loop expression", self.peek().span));
            }
        }
        let t = self.take()?;
        let mut height = 1;
        use Expression::*;
        let kind = match t.text {
            "&" => self.address_expr(depth, blocks, &mut height)?,
            "if" => {
                self.nested += depth + 1;
                let Statement::Tail(expr) = self.conditional(t, 0, true, true)? else {
                    unreachable!()
                };
                self.nested -= depth + 1;
                return self.tail(expr, min, depth, blocks);
            }
            "loop" => {
                self.uses_blocks = true;
                self.nested += depth + 2;
                let body = self.block(0)?;
                self.nested -= depth + 2;
                Loop(label, body)
            }
            "." if self.peek().text == "{" && !self.in_pattern => {
                self.construct(None, t, depth, &mut height, true)?
            }
            "." => {
                let variant = self.name()?;
                self.construct(None, variant, depth, &mut height, blocks)?
            }
            "try" => self.try_expr(t, depth)?,
            "(" => {
                let mut e = self.expr(0, depth + 1)?;
                if self.eat(",") {
                    height += e.height;
                    let mut items = vec![e];
                    loop {
                        if items.len() >= 16 {
                            return Err(limit(t.span));
                        }
                        let value = self.expr(0, depth + 1)?;
                        height = height.max(value.height + 1);
                        items.push(value);
                        if !self.eat(",") || self.peek().text == ")" {
                            break;
                        }
                    }
                    self.expect(")")?;
                    Tuple(items)
                } else {
                    self.expect(")")?;
                    e.span = self.range(t);
                    return self.tail(e, min, depth, blocks);
                }
            }
            "!" | "~" => {
                let e = self.expression(PREFIX, depth + 1, blocks)?;
                height += e.height;
                Not(t.text == "!", Box::new(e))
            }
            "-" => {
                let next = self.peek();
                if next.text.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                    self.take()?;
                    Number(number::Number::parse(next, true)?)
                } else {
                    let e = self.expression(PREFIX, depth + 1, blocks)?;
                    height += e.height;
                    Neg(Box::new(e))
                }
            }
            s if s.starts_with("r\"") || s.starts_with("r#") => {
                let prefix = s.find('"').ok_or_else(|| syntax(t.span))? + 1;
                Data(Type::Str, s.as_bytes()[prefix..s.len() + 1 - prefix].into())
            }
            s if s.starts_with('"') || s.starts_with("b\"") => {
                let bytes = s.starts_with('b');
                let text: String =
                    serde_json::from_str(&s[usize::from(bytes)..]).map_err(|_| syntax(t.span))?;
                Data(
                    if bytes { Type::Bytes } else { Type::Str },
                    text.into_bytes().into(),
                )
            }
            "[" if self.capture_list(self.pos) => self.closure(t, depth, &mut height)?,
            "[" => self.array_expr(depth, &mut height)?,
            "|" => self.lambda_expr(depth, &mut height)?,
            "scope" if self.peek().text == "{" => {
                self.uses_blocks = true;
                self.nested += depth + 2;
                let body = self.block_inner(0, true)?;
                self.nested -= depth + 2;
                Scope(body)
            }
            "select" if self.peek().text == "{" => {
                self.uses_blocks = true;
                self.nested += depth + 2;
                let result = self.select_expr()?;
                self.nested -= depth + 2;
                result
            }
            "match" => self.match_expr(depth, &mut height)?,
            "true" | "false" => Literal(Value::Bool(t.text == "true")),
            s if s.as_bytes()[0].is_ascii_digit() => Number(number::Number::parse(t, false)?),
            // A reference type alias has already been expanded to one canonical token.
            s if s.starts_with('&') => Literal(Value::Type(
                self.types.lookup(s).ok_or_else(|| syntax(t.span))?,
            )),
            s if ident(s.as_bytes()[0]) && !keyword(s) => {
                self.identifier_expr(t, depth, blocks, &mut height)?
            }
            _ => return Err(syntax(t.span)),
        };
        if height > DEPTH {
            return Err(limit(t.span));
        }
        self.tail(
            Expr {
                inferred: Default::default(),
                kind,
                height,
                span: self.range(label.unwrap_or(t)),
            },
            min,
            depth,
            blocks,
        )
    }
    fn address_expr(
        &mut self,
        depth: usize,
        blocks: bool,
        height: &mut usize,
    ) -> Result<Expression<'a>> {
        let writable = self.eat("mut");
        let e = self.expression(PREFIX, depth + 1, blocks)?;
        *height += e.height;
        if !matches!(e.kind, Expression::Literal(Value::Type(_))) {
            let (name, _) = e.receiver_path().ok_or_else(|| {
                diag(
                    "E268",
                    "expected a variable, field or array element",
                    e.span,
                )
            })?;
            self.addressed.entry(name).or_default().insert(None);
            self.uses_blocks = true;
        }
        Ok(Expression::Address {
            place: Box::new(e),
            writable,
        })
    }
    fn try_expr(&mut self, t: Token<'a>, depth: usize) -> Result<Expression<'a>> {
        self.uses_blocks = true;
        self.nested += depth + 2;
        let mut body = self.block_inner(0, true)?;
        self.nested -= depth + 2;
        let Some(Stmt {
            kind: Statement::Tail(value),
            ..
        }) = body.pop()
        else {
            return Err(diag(
                "E233",
                "try requires a final expression without a semicolon",
                self.range(t),
            ));
        };
        Ok(Expression::TryBlock(body, Box::new(value)))
    }
    fn array_expr(&mut self, depth: usize, height: &mut usize) -> Result<Expression<'a>> {
        let mut items = vec![];
        let mut repeat = None;
        while !self.eat("]") {
            let spread = self.eat("..");
            let mut e = self.expr(0, depth + 1)?;
            if spread {
                e = Expr {
                    span: e.span,
                    height: e.height + 1,
                    inferred: Default::default(),
                    kind: Expression::Spread(Box::new(e)),
                };
            }
            *height = (*height).max(1 + e.height);
            items.push(e);
            if items.len() == 1 && self.eat(";") {
                repeat = Some(self.take()?);
                self.expect("]")?;
                break;
            }
            if self.eat("]") {
                break;
            }
            self.expect(",")?;
        }
        Ok(Expression::Array(items, repeat))
    }
    fn lambda_expr(&mut self, depth: usize, height: &mut usize) -> Result<Expression<'a>> {
        self.uses_blocks = true;
        let mut params = vec![];
        if !self.eat("|") {
            loop {
                params.push(self.name()?);
                if params.len() > MAX_REGS {
                    return Err(limit(self.peek().span));
                }
                if self.eat("|") {
                    break;
                }
                self.expect(",")?;
            }
        }
        let body = self.lambda_body(depth, height)?;
        Ok(Expression::Lambda(params, body))
    }
    // The opening parenthesis has already been consumed.
    fn arguments(&mut self, depth: usize, height: &mut usize) -> Result<Vec<Expr<'a>>> {
        let mut args = vec![];
        let mut named = false;
        while !self.eat(")") {
            let label = if self.tokens.get(self.pos + 1).is_some_and(|t| t.text == ":") {
                let name = self.name()?;
                self.expect(":")?;
                named = true;
                Some(name)
            } else if named {
                return Err(diag(
                    "E245",
                    "positional argument after named argument",
                    self.peek().span,
                ));
            } else {
                None
            };
            if self.peek().text == "mut" {
                return Err(diag(
                    "E268",
                    "pass a value directly or use &mut name for a writable reference",
                    self.peek().span,
                ));
            }
            let arg = self.expr(0, depth + 1)?;
            *height = (*height).max(1 + arg.height);
            if *height > DEPTH {
                return Err(limit(arg.span));
            }
            args.push(if let Some(label) = label {
                Expr {
                    inferred: Default::default(),
                    span: self.range(label),
                    height: arg.height,
                    kind: Expression::NamedArg(label, Box::new(arg)),
                }
            } else {
                arg
            });
            if self.eat(")") {
                break;
            }
            self.expect(",")?;
        }
        Ok(args)
    }
    fn tail(
        &mut self,
        mut left: Expr<'a>,
        min: u8,
        depth: usize,
        blocks: bool,
    ) -> Result<Expr<'a>> {
        loop {
            if matches!(self.peek().text, "?" | "." | "(" | "[") {
                self.node(depth)?;
                let mut height = left.height + 1;
                if height > DEPTH {
                    return Err(limit(left.span));
                }
                let start = left.span.start;
                let kind = if self.eat("[") {
                    self.uses_blocks = true;
                    let index = self.expr(0, depth + 1)?;
                    height = height.max(1 + index.height);
                    if height > DEPTH {
                        return Err(limit(index.span));
                    }
                    self.expect("]")?;
                    let get = Token::new("[]", index.span);
                    Expression::Method(Box::new(left), get, vec![index])
                } else if self.eat("(") {
                    let args = self.arguments(depth, &mut height)?;
                    Expression::Invoke(Box::new(left), args)
                } else if self.eat("?") {
                    Expression::Try(Box::new(left))
                } else if self.peek().text == "."
                    && self.tokens.get(self.pos + 1).is_some_and(|t| t.text == "*")
                {
                    self.pos += 2;
                    Expression::Deref(Box::new(left))
                } else {
                    self.take()?;
                    let name = if self.peek().text == "bytes"
                        || self
                            .peek()
                            .text
                            .as_bytes()
                            .first()
                            .is_some_and(u8::is_ascii_digit)
                    {
                        self.take()?
                    } else {
                        self.name()?
                    };
                    if self.eat("(") {
                        if let Some((binding, path)) = left.receiver_path() {
                            self.addressed
                                .entry(binding)
                                .or_default()
                                .insert(Some((name.text, path)));
                        }
                        // A later operand may update the receiver of a method.
                        self.uses_blocks = true;
                        let args = self.arguments(depth, &mut height)?;
                        if blocks && self.trailing_block() {
                            let (params, body) = self.trailing_lambda(depth, name.span)?;
                            Expression::MethodTrailing(Box::new(MethodBlock {
                                receiver: left,
                                method: name,
                                args,
                                params,
                                body,
                            }))
                        } else {
                            Expression::Method(Box::new(left), name, args)
                        }
                    } else {
                        Expression::Field(Box::new(left), name)
                    }
                };
                left = Expr {
                    inferred: Default::default(),
                    span: Span {
                        start,
                        end: self.tokens[self.pos - 1].span.end,
                    },
                    height,
                    kind,
                };
                continue;
            }
            // Range endpoints start at 1, binary operators parse their RHS at 2 or higher.
            if min <= 1 && self.eat("|>") {
                self.node(depth)?;
                let mut height = left.height + 1;
                if height > DEPTH {
                    return Err(limit(left.span));
                }
                let target = self.peek();
                if self.in_pattern
                    || !target.text.as_bytes().first().is_some_and(|&c| ident(c))
                    || keyword(target.text)
                    || target.text == "_"
                    || self.tokens.get(self.pos + 1).is_none_or(|t| t.text != "(")
                {
                    return Err(diag(
                        "E267",
                        "expected a named function call after `|>`",
                        target.span,
                    ));
                }
                self.take()?;
                self.expect("(")?;
                let start = left.span.start;
                let mut args = self.arguments(depth, &mut height)?;
                args.insert(0, left);
                left = Expr {
                    inferred: Default::default(),
                    span: Span {
                        start,
                        end: self.tokens[self.pos - 1].span.end,
                    },
                    height,
                    kind: Expression::Call(target.text, args),
                };
                continue;
            }
            if min == 0 && matches!(self.peek().text, ".." | "..=") {
                let op = self.take()?;
                self.node(depth)?;
                let right = self.expression(1, depth + 1, blocks)?;
                let height = 1 + left.height.max(right.height);
                if height > DEPTH {
                    return Err(limit(op.span));
                }
                return Ok(Expr {
                    inferred: Default::default(),
                    height,
                    span: Span {
                        start: left.span.start,
                        end: right.span.end,
                    },
                    kind: Expression::Range(Box::new(left), Box::new(right), op.text == "..="),
                });
            }
            let Some((prec, op, count)) = infix(&self.tokens[self.pos..]) else {
                break;
            };
            if prec < min
                || (matches!(
                    left.kind,
                    Expression::Field(..) | Expression::Deref(_) | Expression::Method(..)
                ) && self.assignment_at(self.pos).is_some())
            {
                break;
            }
            self.node(depth)?;
            self.pos += count;
            let right = self.expression(prec + 1, depth + 1, blocks)?;
            let height = 1 + left.height.max(right.height);
            let span = Span {
                start: left.span.start,
                end: right.span.end,
            };
            if height > DEPTH {
                return Err(limit(span));
            }
            left = Expr {
                inferred: Default::default(),
                span,
                height,
                kind: Expression::Binary(op, Box::new(left), Box::new(right)),
            };
        }
        Ok(left)
    }
}
