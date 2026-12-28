//! XPath 1.0 over the document, with HTML's rules for names: a test without a prefix matches
//! HTML elements, in any case.
//!
//! An expression has no variables, so the type of each part is known when it is parsed. An
//! evaluation ends after a fixed amount of work: nested predicates can ask for any.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell};
use std::collections::HashSet;

use crate::{Attribute, Dom, Edge, Namespace, Node, NodeData, NodeId};

/// How deep an expression nests at most.
const MAX_DEPTH: usize = 100;
/// The work of one evaluation: a node visited is [`VISIT`], a byte of text is one.
const MAX_WORK: u64 = 1 << 30;
const VISIT: u64 = 16;

/// Why an expression gives no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XPathError {
    /// It is no XPath expression; says why.
    Syntax(String),
    /// It asks for more work than one evaluation may do.
    Work,
}

type R<T> = Result<T, XPathError>;

fn syntax<T>(why: impl Into<String>) -> R<T> {
    Err(XPathError::Syntax(why.into()))
}

/// A node of a result: a node of the tree, or an attribute of it by its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct XPathNode {
    /// The node, or the element that has the attribute.
    pub node: NodeId,
    /// The place of the attribute in [`Node::attrs`].
    pub attr: Option<usize>,
}

impl From<NodeId> for XPathNode {
    fn from(node: NodeId) -> Self {
        Self { node, attr: None }
    }
}

/// What an expression gives.
#[derive(Debug, Clone, PartialEq)]
pub enum XPathValue {
    /// Nodes in document order.
    Nodes(Vec<XPathNode>),
    /// A number.
    Number(f64),
    /// A string.
    Text(String),
    /// True or false.
    Bool(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Nodes,
    Number,
    Text,
    Bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Axis {
    Ancestor,
    AncestorOrSelf,
    Attribute,
    Child,
    Descendant,
    DescendantOrSelf,
    Following,
    FollowingSibling,
    Namespace,
    Parent,
    Preceding,
    PrecedingSibling,
    Itself,
}

const AXES: [(&str, Axis); 13] = [
    ("ancestor", Axis::Ancestor),
    ("ancestor-or-self", Axis::AncestorOrSelf),
    ("attribute", Axis::Attribute),
    ("child", Axis::Child),
    ("descendant", Axis::Descendant),
    ("descendant-or-self", Axis::DescendantOrSelf),
    ("following", Axis::Following),
    ("following-sibling", Axis::FollowingSibling),
    ("namespace", Axis::Namespace),
    ("parent", Axis::Parent),
    ("preceding", Axis::Preceding),
    ("preceding-sibling", Axis::PrecedingSibling),
    ("self", Axis::Itself),
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Test {
    /// `node()`.
    Any,
    Text,
    Comment,
    Instruction(Option<String>),
    /// The prefix as its place in [`XPath::prefixes`], and the local name (`None`: `*`).
    Name(Option<usize>, Option<String>),
}

#[derive(Debug, Clone)]
struct Step {
    axis: Axis,
    test: Test,
    filters: Vec<Expr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Equal,
    Unequal,
    Less,
    LessEqual,
    More,
    MoreEqual,
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
}

#[derive(Debug, Clone)]
enum Expr {
    Or(Vec<Expr>),
    And(Vec<Expr>),
    Union(Vec<Expr>),
    Binary(Op, Box<(Expr, Expr)>),
    Negate(Box<Expr>),
    Number(f64),
    Text(String),
    Call(Function, Vec<Expr>),
    /// The root, then steps.
    Root(Vec<Step>),
    /// The context node, then steps.
    Here(Vec<Step>),
    /// An expression with filters, then steps.
    From(Box<Expr>, Vec<Expr>, Vec<Step>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Function {
    Last,
    Position,
    Count,
    Id,
    LocalName,
    NamespaceUri,
    Name,
    String,
    Concat,
    StartsWith,
    Contains,
    SubstringBefore,
    SubstringAfter,
    Substring,
    StringLength,
    NormalizeSpace,
    Translate,
    Boolean,
    Not,
    True,
    False,
    Lang,
    Number,
    Sum,
    Floor,
    Ceiling,
    Round,
}

/// Name, function, fewest and most arguments, result.
const FUNCTIONS: [(&str, Function, usize, usize, Kind); 27] = [
    ("last", Function::Last, 0, 0, Kind::Number),
    ("position", Function::Position, 0, 0, Kind::Number),
    ("count", Function::Count, 1, 1, Kind::Number),
    ("id", Function::Id, 1, 1, Kind::Nodes),
    ("local-name", Function::LocalName, 0, 1, Kind::Text),
    ("namespace-uri", Function::NamespaceUri, 0, 1, Kind::Text),
    ("name", Function::Name, 0, 1, Kind::Text),
    ("string", Function::String, 0, 1, Kind::Text),
    ("concat", Function::Concat, 2, usize::MAX, Kind::Text),
    ("starts-with", Function::StartsWith, 2, 2, Kind::Bool),
    ("contains", Function::Contains, 2, 2, Kind::Bool),
    (
        "substring-before",
        Function::SubstringBefore,
        2,
        2,
        Kind::Text,
    ),
    (
        "substring-after",
        Function::SubstringAfter,
        2,
        2,
        Kind::Text,
    ),
    ("substring", Function::Substring, 2, 3, Kind::Text),
    ("string-length", Function::StringLength, 0, 1, Kind::Number),
    (
        "normalize-space",
        Function::NormalizeSpace,
        0,
        1,
        Kind::Text,
    ),
    ("translate", Function::Translate, 3, 3, Kind::Text),
    ("boolean", Function::Boolean, 1, 1, Kind::Bool),
    ("not", Function::Not, 1, 1, Kind::Bool),
    ("true", Function::True, 0, 0, Kind::Bool),
    ("false", Function::False, 0, 0, Kind::Bool),
    ("lang", Function::Lang, 1, 1, Kind::Bool),
    ("number", Function::Number, 0, 1, Kind::Number),
    ("sum", Function::Sum, 1, 1, Kind::Number),
    ("floor", Function::Floor, 1, 1, Kind::Number),
    ("ceiling", Function::Ceiling, 1, 1, Kind::Number),
    ("round", Function::Round, 1, 1, Kind::Number),
];

impl Expr {
    fn kind(&self) -> Kind {
        match self {
            Self::Or(_) | Self::And(_) => Kind::Bool,
            Self::Union(_) | Self::Root(_) | Self::Here(_) | Self::From(..) => Kind::Nodes,
            Self::Binary(op, _) => match op {
                Op::Add | Op::Subtract | Op::Multiply | Op::Divide | Op::Remainder => Kind::Number,
                _ => Kind::Bool,
            },
            Self::Negate(_) | Self::Number(_) => Kind::Number,
            Self::Text(_) => Kind::Text,
            Self::Call(f, _) => FUNCTIONS
                .iter()
                .find(|x| x.1 == *f)
                .map_or(Kind::Text, |x| x.4),
        }
    }

    /// Whether the value depends on where the node stands among the others.
    fn positional(&self) -> bool {
        match self {
            Self::Or(v) | Self::And(v) | Self::Union(v) => v.iter().any(Self::positional),
            Self::Binary(_, b) => b.0.positional() || b.1.positional(),
            Self::Negate(e) => e.positional(),
            Self::Call(f, args) => {
                matches!(f, Function::Last | Function::Position)
                    || args.iter().any(Self::positional)
            }
            Self::From(e, ..) => e.positional(),
            Self::Number(_) | Self::Text(_) | Self::Root(_) | Self::Here(_) => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    /// `(`, `)`, `[`, `]`, `,`, `@`, `::`, `.`, `..`.
    Mark(&'static str),
    /// An operator, `/` and `//` among them.
    Op(&'static str),
    Number(f64),
    Text(String),
    /// A name with its prefix; `*` as `None`.
    Name(Option<String>, Option<String>),
}

const MARKS: [&str; 9] = ["::", "..", "(", ")", "[", "]", ",", "@", "."];
const OPS: [&str; 11] = ["//", "!=", "<=", ">=", "/", "|", "+", "-", "=", "<", ">"];
const WORDS: [&str; 4] = ["and", "or", "mod", "div"];

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn name_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

/// The name (without a colon) `s` starts with.
fn ncname(s: &str) -> Option<&str> {
    if !s.starts_with(name_start) {
        return None;
    }
    let end = s
        .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '\u{b7}')))
        .unwrap_or(s.len());
    s.get(..end)
}

fn tokens(mut s: &str) -> R<Vec<Token>> {
    let mut out: Vec<Token> = Vec::new();
    loop {
        s = s.trim_start_matches(is_space);
        let Some(c) = s.chars().next() else {
            return Ok(out);
        };
        // After an operand, `*` multiplies and a name is an operator (XPath §3.7).
        let operand = !matches!(
            out.last(),
            None | Some(Token::Op(_) | Token::Mark("@" | "::" | "(" | "[" | ","))
        );
        let digit = |s: &str| s.starts_with(|c: char| c.is_ascii_digit());
        let (len, token) = if digit(s) || (c == '.' && s.get(1..).is_some_and(digit)) {
            let mut dot = false;
            let end = s
                .find(|c: char| {
                    !(c.is_ascii_digit() || (c == '.' && !std::mem::replace(&mut dot, true)))
                })
                .unwrap_or(s.len());
            let n = s.get(..end).and_then(|n| n.parse().ok());
            (end, Token::Number(n.unwrap_or(f64::NAN)))
        } else if c == '"' || c == '\'' {
            let Some((t, _)) = s.get(1..).and_then(|r| r.split_once(c)) else {
                return syntax("a string has no end");
            };
            (t.len() + 2, Token::Text(t.into()))
        } else if let Some(m) = MARKS.into_iter().find(|m| s.starts_with(m)) {
            (m.len(), Token::Mark(m))
        } else if let Some(o) = OPS.into_iter().find(|o| s.starts_with(o)) {
            (o.len(), Token::Op(o))
        } else if c == '*' && operand {
            (1, Token::Op("*"))
        } else if c == '*' {
            (1, Token::Name(None, None))
        } else if let Some(name) = ncname(s) {
            name_token(s, name, operand)?
        } else if c == '$' {
            return syntax("a variable has no value here");
        } else {
            return syntax(format!("unexpected \"{c}\""));
        };
        out.push(token);
        s = s.get(len..).unwrap_or("");
    }
}

/// The token at the start of `s`, which starts with `name`, and its length.
fn name_token(s: &str, name: &str, operand: bool) -> R<(usize, Token)> {
    if let Some(word) = WORDS.into_iter().find(|w| operand && *w == name) {
        return Ok((name.len(), Token::Op(word)));
    }
    let rest = s
        .get(name.len()..)
        .and_then(|r| r.strip_prefix(':'))
        .filter(|r| !r.starts_with(':'));
    let Some(rest) = rest else {
        return Ok((name.len(), Token::Name(None, Some(name.into()))));
    };
    let start = name.len() + 1;
    if rest.starts_with('*') {
        return Ok((start + 1, Token::Name(Some(name.into()), None)));
    }
    match ncname(rest) {
        Some(l) => Ok((
            start + l.len(),
            Token::Name(Some(name.into()), Some(l.into())),
        )),
        None => syntax(format!("no name after \"{name}:\"")),
    }
}

struct Reader {
    tokens: std::iter::Peekable<std::vec::IntoIter<Token>>,
    next: Option<Token>,
    prefixes: Vec<String>,
    depth: usize,
}

impl Reader {
    fn advance(&mut self) -> Option<Token> {
        let after = self.tokens.next();
        std::mem::replace(&mut self.next, after)
    }

    fn eat(&mut self, t: &Token) -> bool {
        let yes = self.next.as_ref() == Some(t);
        if yes {
            self.advance();
        }
        yes
    }

    fn mark(&mut self, m: &'static str) -> bool {
        self.eat(&Token::Mark(m))
    }

    fn op(&mut self, o: &'static str) -> bool {
        self.eat(&Token::Op(o))
    }

    fn need(&mut self, m: &'static str) -> R<()> {
        if self.mark(m) {
            Ok(())
        } else {
            self.unexpected(&format!("expected \"{m}\""))
        }
    }

    fn unexpected<T>(&self, what: &str) -> R<T> {
        match &self.next {
            None => syntax(format!("{what} at the end")),
            Some(Token::Mark(t) | Token::Op(t)) => syntax(format!("{what} before \"{t}\"")),
            Some(Token::Number(n)) => syntax(format!("{what} before {n}")),
            Some(Token::Text(t)) => syntax(format!("{what} before \"{t}\"")),
            Some(Token::Name(_, n)) => {
                syntax(format!("{what} before \"{}\"", n.as_deref().unwrap_or("*")))
            }
        }
    }

    fn deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        if self.depth >= MAX_DEPTH {
            return syntax("it nests too deep");
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }

    fn expr(&mut self) -> R<Expr> {
        self.deeper(|r| {
            r.list("or", Expr::Or, |r| {
                r.list("and", Expr::And, |r| r.binary(0))
            })
        })
    }

    fn list(
        &mut self,
        op: &'static str,
        make: fn(Vec<Expr>) -> Expr,
        item: impl Fn(&mut Self) -> R<Expr>,
    ) -> R<Expr> {
        let first = item(self)?;
        if self.next != Some(Token::Op(op)) {
            return Ok(first);
        }
        let mut all = vec![first];
        while self.op(op) {
            all.push(item(self)?);
        }
        Ok(make(all))
    }

    /// The operators from equality (0) to multiplication (3), each tighter than the one before.
    fn binary(&mut self, level: usize) -> R<Expr> {
        const LEVELS: [&[(&str, Op)]; 4] = [
            &[("=", Op::Equal), ("!=", Op::Unequal)],
            &[
                ("<", Op::Less),
                ("<=", Op::LessEqual),
                (">", Op::More),
                (">=", Op::MoreEqual),
            ],
            &[("+", Op::Add), ("-", Op::Subtract)],
            &[
                ("*", Op::Multiply),
                ("div", Op::Divide),
                ("mod", Op::Remainder),
            ],
        ];
        let Some(ops) = LEVELS.get(level) else {
            return self.unary();
        };
        let mut left = self.binary(level + 1)?;
        let mut chain = 0;
        while let Some(&(name, op)) = ops
            .iter()
            .find(|(name, _)| matches!(self.next, Some(Token::Op(o)) if o == *name))
        {
            self.op(name);
            chain += 1;
            if chain > MAX_DEPTH {
                return syntax("it has too many operators in a row");
            }
            left = Expr::Binary(op, Box::new((left, self.binary(level + 1)?)));
        }
        Ok(left)
    }

    fn unary(&mut self) -> R<Expr> {
        let mut minus = 0;
        while self.op("-") {
            minus += 1;
        }
        let mut e = self.list("|", Expr::Union, Self::path)?;
        if let Expr::Union(all) = &e
            && all.iter().any(|x| x.kind() != Kind::Nodes)
        {
            return syntax("\"|\" joins node sets only");
        }
        // Two signs cancel out, but the value is a number.
        for _ in 0..if minus > 1 { 2 - minus % 2 } else { minus } {
            e = Expr::Negate(Box::new(e));
        }
        Ok(e)
    }

    fn path(&mut self) -> R<Expr> {
        let start = match self.next.clone() {
            Some(Token::Number(n)) => {
                self.advance();
                Expr::Number(n)
            }
            Some(Token::Text(t)) => {
                self.advance();
                Expr::Text(t)
            }
            Some(Token::Mark("(")) => {
                self.advance();
                let e = self.expr()?;
                self.need(")")?;
                e
            }
            Some(Token::Name(None, Some(name)))
                if self.tokens.peek() == Some(&Token::Mark("("))
                    && !matches!(
                        name.as_str(),
                        "node" | "text" | "comment" | "processing-instruction"
                    ) =>
            {
                self.advance();
                self.advance();
                self.call(&name)?
            }
            Some(Token::Op("/")) => {
                self.advance();
                let more = matches!(
                    self.next,
                    Some(Token::Mark("." | ".." | "@") | Token::Name(..))
                );
                let mut steps = Vec::new();
                if more {
                    self.steps(&mut steps)?;
                }
                return Ok(Expr::Root(steps));
            }
            Some(Token::Op("//")) => {
                let mut steps = Vec::new();
                self.more_steps(&mut steps)?;
                return Ok(Expr::Root(steps));
            }
            _ => {
                let mut steps = Vec::new();
                self.steps(&mut steps)?;
                return Ok(Expr::Here(steps));
            }
        };
        let filters = self.filters()?;
        let mut steps = Vec::new();
        self.more_steps(&mut steps)?;
        if filters.is_empty() && steps.is_empty() {
            return Ok(start);
        }
        if start.kind() != Kind::Nodes {
            return syntax("only a node set has steps and filters");
        }
        Ok(Expr::From(Box::new(start), filters, steps))
    }

    fn call(&mut self, name: &str) -> R<Expr> {
        let Some(&(_, f, fewest, most, _)) = FUNCTIONS.iter().find(|x| x.0 == name) else {
            return syntax(format!("there is no function \"{name}\""));
        };
        let mut args = Vec::new();
        if !self.mark(")") {
            loop {
                args.push(self.expr()?);
                if !self.mark(",") {
                    break;
                }
            }
            self.need(")")?;
        }
        if args.len() < fewest || args.len() > most {
            return syntax(format!("\"{name}\" takes another number of arguments"));
        }
        let nodes = matches!(
            f,
            Function::Count
                | Function::Sum
                | Function::Name
                | Function::LocalName
                | Function::NamespaceUri
        );
        if nodes && args.iter().any(|a| a.kind() != Kind::Nodes) {
            return syntax(format!("\"{name}\" takes a node set"));
        }
        Ok(Expr::Call(f, args))
    }

    fn filters(&mut self) -> R<Vec<Expr>> {
        let mut out = Vec::new();
        while self.mark("[") {
            out.push(self.expr()?);
            self.need("]")?;
        }
        Ok(out)
    }

    fn steps(&mut self, out: &mut Vec<Step>) -> R<()> {
        let s = self.step()?;
        out.push(s);
        self.more_steps(out)
    }

    fn more_steps(&mut self, out: &mut Vec<Step>) -> R<()> {
        loop {
            if self.op("/") {
                let s = self.step()?;
                out.push(s);
            } else if self.op("//") {
                let mut s = self.step()?;
                // `//a` is `/descendant-or-self::node()/child::a`, which is `/descendant::a` as
                // long as no filter counts among the children.
                let counts = |e: &Expr| e.kind() == Kind::Number || e.positional();
                if s.axis == Axis::Child && !s.filters.iter().any(counts) {
                    s.axis = Axis::Descendant;
                } else {
                    out.push(Step {
                        axis: Axis::DescendantOrSelf,
                        test: Test::Any,
                        filters: Vec::new(),
                    });
                }
                out.push(s);
            } else {
                return Ok(());
            }
        }
    }

    fn step(&mut self) -> R<Step> {
        for (mark, axis) in [("..", Axis::Parent), (".", Axis::Itself)] {
            if self.mark(mark) {
                return Ok(Step {
                    axis,
                    test: Test::Any,
                    filters: Vec::new(),
                });
            }
        }
        let mut axis = Axis::Child;
        if self.mark("@") {
            axis = Axis::Attribute;
        } else if self.tokens.peek() == Some(&Token::Mark("::"))
            && let Some(Token::Name(None, Some(name))) = &self.next
        {
            let Some(&(_, a)) = AXES.iter().find(|(n, _)| n == name) else {
                return syntax(format!("there is no axis \"{name}\""));
            };
            axis = a;
            self.advance();
            self.advance();
        }
        let test = self.test()?;
        Ok(Step {
            axis,
            test,
            filters: self.filters()?,
        })
    }

    fn test(&mut self) -> R<Test> {
        let Some(Token::Name(prefix, name)) = self.next.clone() else {
            return self.unexpected("expected a name");
        };
        self.advance();
        if let Some(p) = prefix {
            let at = self.prefixes.iter().position(|x| *x == p);
            let at = at.unwrap_or_else(|| {
                self.prefixes.push(p);
                self.prefixes.len() - 1
            });
            return Ok(Test::Name(Some(at), name));
        }
        if name.is_none() || !self.mark("(") {
            return Ok(Test::Name(None, name));
        }
        let test = match name.as_deref() {
            Some("node") => Test::Any,
            Some("text") => Test::Text,
            Some("comment") => Test::Comment,
            Some("processing-instruction") => match self.next.clone() {
                Some(Token::Text(t)) => {
                    self.advance();
                    Test::Instruction(Some(t))
                }
                _ => Test::Instruction(None),
            },
            other => {
                return syntax(format!(
                    "\"{}()\" is no test for a node",
                    other.unwrap_or_default()
                ));
            }
        };
        self.need(")")?;
        Ok(test)
    }
}

/// A parsed expression.
#[derive(Debug, Clone)]
pub struct XPath {
    expr: Expr,
    prefixes: Vec<String>,
    urls: Vec<String>,
}

impl XPath {
    /// Parses an expression.
    ///
    /// ```
    /// use pageon_dom::{ParseOptions, XPath, XPathValue, parse_document};
    ///
    /// let dom = parse_document("<ul><li>One<li>Two", ParseOptions::default());
    /// let x = XPath::parse("count(//li[contains(., 'T')])").unwrap();
    /// assert_eq!(x.evaluate(&dom, dom.root().into()), Ok(XPathValue::Number(1.0)));
    /// ```
    pub fn parse(s: &str) -> R<Self> {
        let mut tokens = tokens(s)?.into_iter().peekable();
        let next = tokens.next();
        let mut r = Reader {
            tokens,
            next,
            prefixes: Vec::new(),
            depth: 0,
        };
        let expr = r.expr()?;
        if r.next.is_some() {
            return r.unexpected("expected an operator");
        }
        Ok(Self {
            expr,
            prefixes: r.prefixes,
            urls: Vec::new(),
        })
    }

    /// The prefixes whose namespaces [`Self::bind`] has to name.
    pub fn prefixes(&self) -> &[String] {
        &self.prefixes
    }

    /// Names the namespaces of [`Self::prefixes`], in their order.
    pub fn bind(&mut self, urls: Vec<String>) {
        self.urls = urls;
    }

    /// Evaluates the expression at a node.
    pub fn evaluate(&self, dom: &Dom, at: XPathNode) -> R<XPathValue> {
        self.within(dom, at, MAX_WORK)
    }

    fn within(&self, dom: &Dom, at: XPathNode, most: u64) -> R<XPathValue> {
        let mut root = at.node;
        while let Some(p) = dom.parent(root) {
            root = p;
        }
        let run = Run {
            dom,
            urls: &self.urls,
            root,
            html: dom.content_type(root).is_none(),
            left: Cell::new(most),
            order: OnceCell::new(),
        };
        let at = At {
            node: at,
            position: 1,
            size: 1,
        };
        run.value(&self.expr, at)
    }
}

impl XPathValue {
    /// As a string, as `string()` gives it.
    pub fn text(&self, dom: &Dom) -> String {
        match self {
            Self::Nodes(v) => v
                .first()
                .map(|&n| text_of(dom, n).into_owned())
                .unwrap_or_default(),
            Self::Number(n) => number_text(*n),
            Self::Text(t) => t.clone(),
            Self::Bool(b) => b.to_string(),
        }
    }

    /// As a number, as `number()` gives it.
    pub fn number(&self, dom: &Dom) -> f64 {
        match self {
            Self::Number(n) => *n,
            Self::Bool(b) => f64::from(u8::from(*b)),
            _ => parse_number(&self.text(dom)),
        }
    }

    /// As true or false, as `boolean()` gives it.
    pub fn bool(&self) -> bool {
        match self {
            Self::Nodes(v) => !v.is_empty(),
            Self::Number(n) => *n != 0.0 && !n.is_nan(),
            Self::Text(t) => !t.is_empty(),
            Self::Bool(b) => *b,
        }
    }
}

fn number_text(n: f64) -> String {
    if n == 0.0 {
        "0".into()
    } else if n.is_infinite() {
        if n > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else {
        n.to_string()
    }
}

fn parse_number(s: &str) -> f64 {
    let s = s.trim_matches(is_space);
    let digits = s.strip_prefix('-').unwrap_or(s);
    if digits.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        s.parse().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

fn attr_of(dom: &Dom, n: XPathNode) -> Option<&Attribute> {
    dom.get(n.node)?.attrs().get(n.attr?)
}

fn text_of(dom: &Dom, n: XPathNode) -> Cow<'_, str> {
    if n.attr.is_some() {
        return attr_of(dom, n).map_or("", |a| &a.value).into();
    }
    match dom.get(n.node).map(|x| &x.data) {
        Some(
            NodeData::Text(t)
            | NodeData::Comment(t)
            | NodeData::ProcessingInstruction { data: t, .. },
        ) => t.as_str().into(),
        Some(_) => {
            let mut out = String::new();
            for e in dom.traverse(n.node) {
                if let Edge::Enter(n) = e
                    && let Some(NodeData::Text(t)) = dom.get(n).map(|x| &x.data)
                {
                    out.push_str(t);
                }
            }
            out.into()
        }
        None => "".into(),
    }
}

#[derive(Clone, Copy)]
struct At {
    node: XPathNode,
    position: usize,
    size: usize,
}

struct Run<'a> {
    dom: &'a Dom,
    urls: &'a [String],
    root: NodeId,
    /// The document is an HTML one.
    html: bool,
    /// The work that is left.
    left: Cell<u64>,
    /// Where each node stands in the document, by its index.
    order: OnceCell<Vec<u32>>,
}

impl Run<'_> {
    fn spend(&self, n: u64) -> R<()> {
        let left = self.left.get().checked_sub(n).ok_or(XPathError::Work)?;
        self.left.set(left);
        Ok(())
    }

    fn text(&self, n: XPathNode) -> R<Cow<'_, str>> {
        let t = text_of(self.dom, n);
        self.spend(VISIT + t.len() as u64)?;
        Ok(t)
    }

    fn as_text(&self, e: &Expr, at: At) -> R<Cow<'_, str>> {
        match self.value(e, at)? {
            XPathValue::Nodes(v) => v.first().map_or(Ok("".into()), |&n| self.text(n)),
            XPathValue::Text(t) => Ok(t.into()),
            v => Ok(v.text(self.dom).into()),
        }
    }

    fn as_number(&self, e: &Expr, at: At) -> R<f64> {
        Ok(match self.value(e, at)? {
            XPathValue::Nodes(v) => match v.first() {
                Some(&n) => parse_number(&self.text(n)?),
                None => f64::NAN,
            },
            v => v.number(self.dom),
        })
    }

    fn nodes(&self, e: &Expr, at: At) -> R<Vec<XPathNode>> {
        match self.value(e, at)? {
            XPathValue::Nodes(v) => Ok(v),
            _ => Ok(Vec::new()),
        }
    }

    fn value(&self, e: &Expr, at: At) -> R<XPathValue> {
        self.spend(1)?;
        Ok(match e {
            Expr::Or(v) => {
                for e in v {
                    if self.value(e, at)?.bool() {
                        return Ok(XPathValue::Bool(true));
                    }
                }
                XPathValue::Bool(false)
            }
            Expr::And(v) => {
                for e in v {
                    if !self.value(e, at)?.bool() {
                        return Ok(XPathValue::Bool(false));
                    }
                }
                XPathValue::Bool(true)
            }
            Expr::Union(v) => {
                let mut all = Vec::new();
                for e in v {
                    all.extend(self.nodes(e, at)?);
                }
                self.sort(&mut all)?;
                XPathValue::Nodes(all)
            }
            Expr::Binary(op, b) => self.binary(*op, &b.0, &b.1, at)?,
            Expr::Negate(e) => XPathValue::Number(-self.as_number(e, at)?),
            Expr::Number(n) => XPathValue::Number(*n),
            Expr::Text(t) => {
                self.spend(t.len() as u64)?;
                XPathValue::Text(t.clone())
            }
            Expr::Call(f, args) => self.call(*f, args, at)?,
            Expr::Root(steps) => XPathValue::Nodes(self.walk(vec![self.root.into()], steps)?),
            Expr::Here(steps) => XPathValue::Nodes(self.walk(vec![at.node], steps)?),
            Expr::From(e, filters, steps) => {
                let from = self.filter(self.nodes(e, at)?, filters)?;
                XPathValue::Nodes(self.walk(from, steps)?)
            }
        })
    }

    fn binary(&self, op: Op, a: &Expr, b: &Expr, at: At) -> R<XPathValue> {
        let number = match op {
            Op::Add => |a: f64, b: f64| a + b,
            Op::Subtract => |a, b| a - b,
            Op::Multiply => |a, b| a * b,
            Op::Divide => |a, b| a / b,
            Op::Remainder => |a, b| a % b,
            _ => {
                let (a, b) = (self.value(a, at)?, self.value(b, at)?);
                return Ok(XPathValue::Bool(self.compare(op, &a, &b)?));
            }
        };
        Ok(XPathValue::Number(number(
            self.as_number(a, at)?,
            self.as_number(b, at)?,
        )))
    }

    /// XPath §3.4: node sets compare by any of their nodes.
    fn compare(&self, op: Op, a: &XPathValue, b: &XPathValue) -> R<bool> {
        use XPathValue::{Bool, Nodes, Number, Text};
        let equality = matches!(op, Op::Equal | Op::Unequal);
        let numbers = |a: f64, b: f64| match op {
            Op::Equal => a == b,
            Op::Unequal => a != b,
            Op::Less => a < b,
            Op::LessEqual => a <= b,
            Op::More => a > b,
            _ => a >= b,
        };
        let same = |yes: bool| yes == (op == Op::Equal);
        Ok(match (a, b) {
            (Nodes(_), Bool(_)) | (Bool(_), Nodes(_)) => {
                numbers(f64::from(u8::from(a.bool())), f64::from(u8::from(b.bool())))
            }
            (Nodes(x), Nodes(y)) => {
                let texts =
                    |v: &[XPathNode]| v.iter().map(|&n| self.text(n)).collect::<R<Vec<_>>>();
                let (x, y) = (texts(x)?, texts(y)?);
                if op == Op::Equal {
                    let x: HashSet<Cow<'_, str>> = x.into_iter().collect();
                    return Ok(y.iter().any(|t| x.contains(t)));
                }
                self.spend((x.len() as u64).saturating_mul(y.len() as u64))?;
                if op == Op::Unequal {
                    return Ok(x.iter().any(|a| y.iter().any(|b| a != b)));
                }
                let parse =
                    |v: Vec<Cow<'_, str>>| v.iter().map(|t| parse_number(t)).collect::<Vec<_>>();
                let (x, y) = (parse(x), parse(y));
                x.iter().any(|&a| y.iter().any(|&b| numbers(a, b)))
            }
            (Nodes(v), other) | (other, Nodes(v)) => {
                let left = matches!(a, Nodes(_));
                let number = other.number(self.dom);
                for &n in v {
                    let t = self.text(n)?;
                    let yes = match other {
                        Text(o) if equality => same(t == *o),
                        _ if left => numbers(parse_number(&t), number),
                        _ => numbers(number, parse_number(&t)),
                    };
                    if yes {
                        return Ok(true);
                    }
                }
                false
            }
            _ if !equality => numbers(a.number(self.dom), b.number(self.dom)),
            (Bool(_), _) | (_, Bool(_)) => same(a.bool() == b.bool()),
            (Number(_), _) | (_, Number(_)) => numbers(a.number(self.dom), b.number(self.dom)),
            (Text(a), Text(b)) => same(a == b),
        })
    }

    fn call(&self, f: Function, args: &[Expr], at: At) -> R<XPathValue> {
        use XPathValue::{Bool, Nodes, Number, Text};
        // The argument, or the context node.
        let text = |i: usize| match args.get(i) {
            Some(e) => self.as_text(e, at),
            None => self.text(at.node),
        };
        let number = |i: usize| match args.get(i) {
            Some(e) => self.as_number(e, at),
            None => Ok(parse_number(&self.text(at.node)?)),
        };
        let nodes = |i: usize| match args.get(i) {
            Some(e) => self.nodes(e, at),
            None => Ok(vec![at.node]),
        };
        let bool = || match args.first() {
            Some(e) => Ok(self.value(e, at)?.bool()),
            None => Ok(false),
        };
        Ok(match f {
            Function::Last => Number(at.size as f64),
            Function::Position => Number(at.position as f64),
            Function::Count => Number(nodes(0)?.len() as f64),
            Function::Id => self.by_id(args, at)?,
            Function::LocalName | Function::Name => {
                let n = nodes(0)?.first().copied();
                Text(
                    n.map(|n| self.name(n, f == Function::Name))
                        .unwrap_or_default(),
                )
            }
            Function::NamespaceUri => Text(match nodes(0)?.first() {
                Some(&n) if n.attr.is_some() => attr_of(self.dom, n)
                    .map(|a| a.name.ns.to_string())
                    .unwrap_or_default(),
                Some(n) => self
                    .dom
                    .get(n.node)
                    .map(|x| x.namespace_url().into())
                    .unwrap_or_default(),
                None => String::new(),
            }),
            Function::String => Text(text(0)?.into_owned()),
            Function::Concat => {
                let mut out = String::new();
                for i in 0..args.len() {
                    out.push_str(&text(i)?);
                }
                Text(out)
            }
            Function::StartsWith => Bool(text(0)?.starts_with(&*text(1)?)),
            Function::Contains => Bool(text(0)?.contains(&*text(1)?)),
            Function::SubstringBefore => {
                let (a, b) = (text(0)?, text(1)?);
                Text(a.split_once(&*b).map(|x| x.0.into()).unwrap_or_default())
            }
            Function::SubstringAfter => {
                let (a, b) = (text(0)?, text(1)?);
                Text(a.split_once(&*b).map(|x| x.1.into()).unwrap_or_default())
            }
            Function::Substring => {
                let from = round(number(1)?);
                let to = match args.len() {
                    3 => from + round(number(2)?),
                    _ => f64::INFINITY,
                };
                let within = |i: usize| (i + 1) as f64 >= from && ((i + 1) as f64) < to;
                let t = text(0)?;
                Text(
                    t.chars()
                        .enumerate()
                        .filter(|&(i, _)| within(i))
                        .map(|(_, c)| c)
                        .collect(),
                )
            }
            Function::StringLength => Number(text(0)?.chars().count() as f64),
            Function::NormalizeSpace => {
                let t = text(0)?;
                let words: Vec<&str> = t.split(is_space).filter(|w| !w.is_empty()).collect();
                Text(words.join(" "))
            }
            Function::Translate => {
                let (t, from, to) = (text(0)?, text(1)?, text(2)?);
                let mut map = std::collections::HashMap::new();
                let mut to = to.chars();
                for c in from.chars() {
                    let t = to.next();
                    map.entry(c).or_insert(t);
                }
                Text(
                    t.chars()
                        .filter_map(|c| map.get(&c).copied().unwrap_or(Some(c)))
                        .collect(),
                )
            }
            Function::Boolean => Bool(bool()?),
            Function::Not => Bool(!bool()?),
            Function::True => Bool(true),
            Function::False => Bool(false),
            Function::Lang => Bool(self.lang(at.node, &text(0)?)),
            Function::Number => Number(number(0)?),
            Function::Sum => {
                let mut sum = 0.0;
                for n in nodes(0)? {
                    sum += parse_number(&self.text(n)?);
                }
                Number(sum)
            }
            Function::Floor => Number(number(0)?.floor()),
            Function::Ceiling => Number(number(0)?.ceil()),
            Function::Round => Number(round(number(0)?)),
        })
        .inspect(|v| debug_assert!(!matches!(v, Nodes(_)) || f == Function::Id))
    }

    fn by_id(&self, args: &[Expr], at: At) -> R<XPathValue> {
        let Some(e) = args.first() else {
            return Ok(XPathValue::Nodes(Vec::new()));
        };
        let ids = match self.value(e, at)? {
            XPathValue::Nodes(v) => v
                .into_iter()
                .map(|n| self.text(n))
                .collect::<R<Vec<_>>>()?
                .join(" "),
            v => v.text(self.dom),
        };
        let mut wanted: HashSet<&str> = ids.split(is_space).filter(|w| !w.is_empty()).collect();
        let mut out = Vec::new();
        for n in self.below(self.root) {
            if wanted.is_empty() {
                break;
            }
            self.spend(VISIT)?;
            if let Some(id) = self.dom.get(n).and_then(|x| x.attr("id"))
                && wanted.remove(id)
            {
                out.push(n.into());
            }
        }
        Ok(XPathValue::Nodes(out))
    }

    fn name(&self, n: XPathNode, qualified: bool) -> String {
        if n.attr.is_some() {
            return attr_of(self.dom, n)
                .map(|a| {
                    if qualified {
                        a.qualified_name()
                    } else {
                        a.local_name().into()
                    }
                })
                .unwrap_or_default();
        }
        match self.dom.get(n.node).map(|x| &x.data) {
            Some(NodeData::Element { name, .. }) => match &name.prefix {
                Some(p) if qualified => format!("{p}:{}", name.local),
                _ => name.local.to_string(),
            },
            Some(NodeData::ProcessingInstruction { target, .. }) => target.clone(),
            _ => String::new(),
        }
    }

    fn lang(&self, at: XPathNode, wanted: &str) -> bool {
        const XML: &str = "http://www.w3.org/XML/1998/namespace";
        let own = std::iter::once(at.node).chain(self.dom.ancestors(at.node));
        let lang = own
            .filter_map(|n| self.dom.get(n)?.attr_ns(XML, "lang"))
            .next();
        lang.is_some_and(|l| {
            l.get(..wanted.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(wanted))
                && matches!(l.as_bytes().get(wanted.len()), None | Some(b'-'))
        })
    }

    /// `start` and what is below it, in document order.
    fn below(&self, start: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.dom.traverse(start).filter_map(|e| match e {
            Edge::Enter(n) => Some(n),
            Edge::Leave(_) => None,
        })
    }

    /// Puts nodes in document order, each once.
    fn sort(&self, v: &mut Vec<XPathNode>) -> R<()> {
        if v.len() < 2 {
            return Ok(());
        }
        if self.order.get().is_none() {
            let mut order = vec![0; self.dom.index_bound()];
            let mut place = 0_u32;
            for n in self.below(self.root) {
                self.spend(VISIT)?;
                place += 1;
                if let Some(o) = order.get_mut(n.index() as usize) {
                    *o = place;
                }
            }
            let _ = self.order.set(order);
        }
        self.spend(v.len() as u64 * VISIT)?;
        let order = self.order.get().map_or(&[][..], Vec::as_slice);
        v.sort_unstable_by_key(|n| {
            (
                order.get(n.node.index() as usize).copied().unwrap_or(0),
                n.attr.map_or(0, |a| a + 1),
            )
        });
        v.dedup();
        Ok(())
    }

    fn filter(&self, mut v: Vec<XPathNode>, filters: &[Expr]) -> R<Vec<XPathNode>> {
        for f in filters {
            let size = v.len();
            let mut kept = Vec::new();
            for (i, node) in v.into_iter().enumerate() {
                let position = i + 1;
                let at = At {
                    node,
                    position,
                    size,
                };
                if match self.value(f, at)? {
                    XPathValue::Number(n) => n == position as f64,
                    x => x.bool(),
                } {
                    kept.push(node);
                }
            }
            v = kept;
        }
        Ok(v)
    }

    fn walk(&self, mut from: Vec<XPathNode>, steps: &[Step]) -> R<Vec<XPathNode>> {
        for s in steps {
            let several = from.len() > 1;
            let mut all = Vec::new();
            for n in from {
                let found = self.filter(self.step(n, s)?, &s.filters)?;
                if several {
                    all.extend(found);
                } else {
                    all = found;
                }
            }
            let backwards = matches!(
                s.axis,
                Axis::Ancestor | Axis::AncestorOrSelf | Axis::Preceding | Axis::PrecedingSibling
            );
            if several && !matches!(s.axis, Axis::Itself | Axis::Attribute) {
                self.sort(&mut all)?;
            } else if backwards {
                all.reverse();
            }
            from = all;
        }
        Ok(from)
    }

    /// The nodes of one step from one node, in the order of the axis.
    fn step(&self, from: XPathNode, s: &Step) -> R<Vec<XPathNode>> {
        let dom = self.dom;
        let at = from.node;
        let own = from.attr.is_some();
        let itself = matches!(
            s.axis,
            Axis::Itself | Axis::AncestorOrSelf | Axis::DescendantOrSelf
        );
        let mut out = Vec::new();
        if own && itself {
            if s.test == Test::Any {
                out.push(from);
            }
            if s.axis != Axis::AncestorOrSelf {
                return Ok(out);
            }
        }
        if s.axis == Axis::Attribute {
            self.spend(VISIT)?;
            let attrs = dom.get(at).filter(|_| !own).map(Node::attrs);
            for (i, a) in attrs.unwrap_or_default().iter().enumerate() {
                if self.matches_attr(&s.test, a) {
                    out.push(XPathNode {
                        node: at,
                        attr: Some(i),
                    });
                }
            }
            return Ok(out);
        }
        let mut take = |n: NodeId| {
            self.spend(VISIT)?;
            if dom.get(n).is_some_and(|x| self.matches(&s.test, x)) {
                out.push(n.into());
            }
            Ok(())
        };
        match s.axis {
            Axis::Namespace | Axis::Attribute => {}
            Axis::Itself => take(at)?,
            Axis::Parent if own => take(at)?,
            Axis::Parent => {
                if let Some(p) = dom.parent(at) {
                    take(p)?;
                }
            }
            Axis::Ancestor | Axis::AncestorOrSelf => {
                if own || itself {
                    take(at)?;
                }
                for n in dom.ancestors(at) {
                    take(n)?;
                }
            }
            Axis::Child | Axis::Descendant | Axis::FollowingSibling | Axis::PrecedingSibling
                if own => {}
            Axis::Child => {
                for n in dom.children(at) {
                    take(n)?;
                }
            }
            Axis::Descendant | Axis::DescendantOrSelf => {
                for n in self.below(at).skip(usize::from(!itself)) {
                    take(n)?;
                }
            }
            Axis::FollowingSibling => {
                let mut next = dom.next_sibling(at);
                while let Some(n) = next {
                    take(n)?;
                    next = dom.next_sibling(n);
                }
            }
            Axis::PrecedingSibling => {
                let mut next = dom.prev_sibling(at);
                while let Some(n) = next {
                    take(n)?;
                    next = dom.prev_sibling(n);
                }
            }
            Axis::Following => {
                if own {
                    for n in self.below(at).skip(1) {
                        take(n)?;
                    }
                }
                for up in std::iter::once(at).chain(dom.ancestors(at)) {
                    let mut next = dom.next_sibling(up);
                    while let Some(n) = next {
                        for n in self.below(n) {
                            take(n)?;
                        }
                        next = dom.next_sibling(n);
                    }
                }
            }
            Axis::Preceding => {
                for up in std::iter::once(at).chain(dom.ancestors(at)) {
                    let mut next = dom.prev_sibling(up);
                    while let Some(top) = next {
                        // Backwards through what is below `top`, and `top` last.
                        let mut n = top;
                        while let Some(c) = dom.last_child(n) {
                            n = c;
                        }
                        loop {
                            take(n)?;
                            if n == top {
                                break;
                            }
                            if let Some(p) = dom.prev_sibling(n) {
                                n = p;
                                while let Some(c) = dom.last_child(n) {
                                    n = c;
                                }
                            } else if let Some(p) = dom.parent(n) {
                                n = p;
                            } else {
                                break;
                            }
                        }
                        next = dom.prev_sibling(top);
                    }
                }
            }
        }
        Ok(out)
    }

    fn url(&self, prefix: usize) -> &str {
        self.urls.get(prefix).map_or("", String::as_str)
    }

    fn matches(&self, t: &Test, n: &Node) -> bool {
        match (t, &n.data) {
            (_, NodeData::Doctype { .. }) => false,
            (Test::Any, _)
            | (Test::Text, NodeData::Text(_))
            | (Test::Comment, NodeData::Comment(_))
            | (Test::Instruction(None), NodeData::ProcessingInstruction { .. }) => true,
            (Test::Instruction(Some(t)), NodeData::ProcessingInstruction { target, .. }) => {
                t == target
            }
            (Test::Name(prefix, local), NodeData::Element { name, .. }) => {
                let html = self.html && n.namespace() == Some(Namespace::Html);
                let ns = match prefix {
                    Some(p) => *name.ns == *self.url(*p),
                    None => local.is_none() || html || (!self.html && name.ns.is_empty()),
                };
                ns && local.as_ref().is_none_or(|l| {
                    if html {
                        l.eq_ignore_ascii_case(&name.local)
                    } else {
                        *l == *name.local
                    }
                })
            }
            _ => false,
        }
    }

    fn matches_attr(&self, t: &Test, a: &Attribute) -> bool {
        if a.namespace() == Namespace::Xmlns {
            return false;
        }
        match t {
            Test::Any => true,
            Test::Name(prefix, local) => {
                let ns = match prefix {
                    Some(p) => *a.name.ns == *self.url(*p),
                    None => local.is_none() || a.name.ns.is_empty(),
                };
                ns && local.as_ref().is_none_or(|l| *l == *a.name.local)
            }
            _ => false,
        }
    }
}

/// To the nearest whole number, halves up.
fn round(n: f64) -> f64 {
    (n + 0.5).floor()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ParseOptions, parse_document};

    const PAGE: &str =
        "<!doctype html><html lang=en><body id=b><h1 class='t big'>Title</h1><!--c-->
        <ul id=u><li data-n=1>One<li data-n=2 class=x>Two <b>bold</b><li data-n=10>Ten</ul>
        <table><tr><td>a<td>b<tr><td>c<td>d</table><svg><g id=g></g></svg><p id=p>End</p>";

    fn run(x: &str) -> String {
        let dom = parse_document(PAGE, ParseOptions::default());
        let q = match XPath::parse(x) {
            Ok(q) => q,
            Err(e) => return format!("{e:?}"),
        };
        match q.evaluate(&dom, dom.root().into()) {
            Ok(XPathValue::Nodes(v)) => {
                let all: Vec<String> = v
                    .iter()
                    .map(|&n| match dom.get(n.node).map(|x| &x.data) {
                        _ if n.attr.is_some() => format!("@{}", text_of(&dom, n)),
                        Some(NodeData::Element { name, .. }) => {
                            let id = dom.get(n.node).and_then(|x| x.attr("id"));
                            id.map_or_else(|| name.local.to_string(), |i| format!("#{i}"))
                        }
                        _ => format!("{:?}", text_of(&dom, n).trim()),
                    })
                    .collect();
                all.join(" ")
            }
            Ok(v) => v.text(&dom),
            Err(e) => format!("{e:?}"),
        }
    }

    #[test]
    fn paths_find_nodes() {
        for (x, want) in [
            ("/html/body/h1", "h1"),
            ("//LI[2]/b", "b"),
            ("//li[@data-n > 1]/@data-n", "@2 @10"),
            ("//li[last()]/text()", "\"Ten\""),
            ("//td[1]", "td td"),
            ("(//td)[1]/following::td", "td td td"),
            ("//td[. = 'd']/preceding::td[1]", "td"),
            ("//b/ancestor::*", "html #b #u li"),
            ("//b/ancestor::*[1]/@data-n", "@2"),
            ("//li[@class='x']/preceding-sibling::li/@data-n", "@1"),
            ("//li[1]/following-sibling::li[1]/@data-n", "@2"),
            ("//h1[contains(concat(' ', @class, ' '), ' big ')]", "h1"),
            ("//comment()", "\"c\""),
            ("//svg", ""),
            ("//*[local-name() = 'svg']/*", "#g"),
            ("id('p u')", "#u #p"),
            ("//p | //h1 | //p", "h1 #p"),
            ("//ul/..", "#b"),
            ("//@id/..", "#b #u #g #p"),
            ("//b/../../li[normalize-space() = 'Two bold']/@class", "@x"),
            ("//li[not(@class)][2]/@data-n", "@10"),
            ("//*[self::h1 or self::p]", "h1 #p"),
            ("/", "\"Title\\n        OneTwo boldTen\\n        abcdEnd\""),
        ] {
            assert_eq!(run(x), want, "{x}");
        }
    }

    #[test]
    fn expressions_have_values() {
        for (x, want) in [
            ("count(//li)", "3"),
            ("sum(//li/@data-n) div 2", "6.5"),
            ("2 + 3 * 4 - 1", "13"),
            ("-(3) - -2", "-1"),
            ("--3", "3"),
            ("5 mod 3", "2"),
            ("-5 mod 2", "-1"),
            ("1 div 0", "Infinity"),
            ("0 div 0", "NaN"),
            ("1 < 2 = true()", "true"),
            ("//li = 'One'", "true"),
            ("//li != 'One'", "true"),
            ("//li/@data-n < //li/@data-n", "true"),
            ("//nothing = true()", "false"),
            ("string(//li[2])", "Two bold"),
            ("substring('12345', 1.5, 2.6)", "234"),
            ("substring('12345', 0, 3)", "12"),
            ("substring('12345', -42, 1 div 0)", "12345"),
            ("substring-before('1999/04', '/')", "1999"),
            ("substring-after('1999/04', '/')", "04"),
            ("translate('--aaa--', 'abc-', 'ABC')", "AAA"),
            ("string-length('grün')", "4"),
            ("normalize-space('  a \n b ')", "a b"),
            ("round(-2.5)", "-2"),
            ("number('1e3')", "NaN"),
            ("number(' -.5 ')", "-0.5"),
            ("name(//ul)", "ul"),
            ("starts-with(//h1, 'Ti') and not(false())", "true"),
        ] {
            assert_eq!(run(x), want, "{x}");
        }
    }

    #[test]
    fn what_is_no_expression_is_refused() {
        for x in [
            "",
            "//",
            "//li[",
            "//li]",
            "li li",
            "'a",
            "$v",
            "foo()",
            "count()",
            "count(1)",
            "1 | 2",
            "'a'[1]",
            "bad::li",
            "a:",
            "@@id",
            "#x",
            "div/foo()",
        ] {
            assert!(matches!(XPath::parse(x), Err(XPathError::Syntax(_))), "{x}");
        }
        let deep = format!("{}1{}", "(".repeat(5000), ")".repeat(5000));
        assert!(XPath::parse(&deep).is_err());
        assert!(XPath::parse(&format!("1{}", "+1".repeat(5000))).is_err());
        assert!(XPath::parse(&format!("a{}", " or a".repeat(5000))).is_ok());
        assert!(XPath::parse(&format!("{}1", "-".repeat(50_000))).is_ok());
    }

    #[test]
    fn endless_work_ends() {
        let page = "<i></i>".repeat(3000);
        let dom = parse_document(&page, ParseOptions::default());
        let q = XPath::parse("//*[count(//*[count(//*) > 1]) > 1]")
            .map(|q| q.within(&dom, dom.root().into(), 1 << 20));
        assert_eq!(q, Ok(Err(XPathError::Work)));
    }

    #[test]
    fn prefixes_are_bound() {
        let dom = parse_document(PAGE, ParseOptions::default());
        let Ok(mut q) = XPath::parse("count(//s:g | //h:li)") else {
            panic!("no expression");
        };
        assert_eq!(q.prefixes(), ["s", "h"]);
        q.bind(vec![
            "http://www.w3.org/2000/svg".into(),
            "http://www.w3.org/1999/xhtml".into(),
        ]);
        assert_eq!(
            q.evaluate(&dom, dom.root().into()),
            Ok(XPathValue::Number(4.0))
        );
    }
}
