//! FontForge's own scripting language (`.pe` files, `fontforge -script`),
//! after scripting.cpp: statements `if/elseif/else/endif`, `while … endloop`,
//! `foreach … endloop` (once per selected glyph), `break`, `return`,
//! `shift`; C-like expressions with assignment operators, `++`/`--`,
//! arrays and indexing; integers (decimal, octal `0…`, hex `0x…`), reals,
//! Unicode `0u…`, strings in single or double quotes; variables local
//! (`name`), per font (`@name`), global (`_name`) and built-in (`$name`,
//! `$1`…). Builtins are in `builtins.rs`.

mod builtins;

use std::collections::HashMap;

use crate::font::Font;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Void,
    Int(i64),
    Real(f64),
    Unicode(u32),
    Str(String),
    Arr(Vec<Value>),
}

impl Value {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Real(r) => Some(*r),
            Value::Unicode(u) => Some(*u as f64),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        self.as_f64().map(|v| v as i64)
    }
    fn truthy(&self) -> bool {
        match self {
            Value::Int(i) => *i != 0,
            Value::Real(r) => *r != 0.0,
            Value::Unicode(u) => *u != 0,
            Value::Str(s) => !s.is_empty(),
            Value::Arr(a) => !a.is_empty(),
            Value::Void => false,
        }
    }
    pub fn text(&self) -> String {
        match self {
            Value::Int(i) => i.to_string(),
            // Script reals are floats, printed with "%g" (PrintVal).
            Value::Real(r) => format_g(*r as f32 as f64),
            Value::Unicode(u) => format!("0u{u:04X}"),
            Value::Str(s) => s.clone(),
            // An element after an array starts a new line.
            Value::Arr(a) => {
                let mut out = String::from("[");
                a.iter().enumerate().for_each(|(k, v)| {
                    if k > 0 {
                        out.push(',');
                        if matches!(a[k - 1], Value::Arr(_)) {
                            out.push('\n');
                        }
                    }
                    out += &v.text();
                });
                out + "]"
            }
            Value::Void => "<void>".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Name(String),
    Int(i64),
    Real(f64),
    Uni(u32),
    Str(String),
    Op(&'static str),
    Eos,
}

const OPS: [&str; 33] = ["+=", "-=", "*=", "/=", "%=", "++", "--", "==", "!=", "<=", ">=", "&&", "||", "(", ")", "[", "]", ",", ":", "+", "-", "*", "/", "%", "!", "~", "&", "|", "^", "=", "<", ">", ";"];

fn lex(src: &str) -> Result<Vec<(Tok, usize)>, String> {
    let b: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let (mut i, mut line, mut depth) = (0, 1usize, 0i32);
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied().unwrap_or('\0');
        if c == '\n' {
            line += 1;
            if depth == 0 {
                out.push((Tok::Eos, line - 1));
            }
            i += 1;
        } else if c == '\\' && next == '\n' {
            // A backslash continues the line.
            line += 1;
            i += 2;
        } else if c.is_whitespace() {
            i += 1;
        } else if c == '#' || (c == '/' && next == '/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == '*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                if b[i] == '\n' {
                    line += 1;
                }
                i += 1;
            }
            i += 2;
        } else if c.is_alphabetic() || c == '$' || c == '_' || c == '@' || (c == '.' && !next.is_ascii_digit()) {
            let s = i;
            while i < b.len() && (b[i].is_alphanumeric() || "$_.@".contains(b[i])) {
                i += 1;
            }
            out.push((Tok::Name(b[s..i].iter().collect()), line));
        } else if c.is_ascii_digit() || c == '.' {
            let s = i;
            if c == '0' && (next == 'x' || next == 'X' || next == 'u' || next == 'U') {
                i += 2;
                let h = i;
                while i < b.len() && b[i].is_ascii_hexdigit() {
                    i += 1;
                }
                let v = i64::from_str_radix(&b[h..i].iter().collect::<String>(), 16).unwrap_or(0);
                out.push((if next == 'u' || next == 'U' { Tok::Uni(v as u32) } else { Tok::Int(v) }, line));
                continue;
            }
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == '.' || ((b[i] == 'e' || b[i] == 'E') && i > s) || ((b[i] == '-' || b[i] == '+') && (b[i - 1] == 'e' || b[i - 1] == 'E'))) {
                i += 1;
            }
            let t: String = b[s..i].iter().collect();
            if t.contains(['.', 'e', 'E']) {
                out.push((Tok::Real(t.parse().map_err(|_| format!("line {line}: bad number {t}"))?), line));
            } else if t.len() > 1 && t.starts_with('0') {
                out.push((Tok::Int(i64::from_str_radix(&t[1..], 8).unwrap_or(0)), line));
            } else {
                out.push((Tok::Int(t.parse().unwrap_or(0)), line));
            }
        } else if c == '"' || c == '\'' {
            i += 1;
            let mut s = String::new();
            while i < b.len() && b[i] != c && b[i] != '\n' {
                if b[i] == '\\' && i + 1 < b.len() {
                    i += 1;
                    s.push(match b[i] {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        other => other,
                    });
                } else {
                    s.push(b[i]);
                }
                i += 1;
            }
            i += 1;
            out.push((Tok::Str(s), line));
        } else {
            let op = OPS.iter().find(|o| src[src.char_indices().nth(i).map_or(src.len(), |(p, _)| p)..].starts_with(**o)).ok_or_else(|| format!("line {line}: unexpected {c}"))?;
            match *op {
                "(" | "[" => depth += 1,
                ")" | "]" => depth -= 1,
                _ => {}
            }
            i += op.chars().count();
            out.push((if *op == ";" { Tok::Eos } else { Tok::Op(op) }, line));
        }
    }
    out.push((Tok::Eos, line));
    Ok(out)
}

#[derive(Clone, Debug)]
enum Expr {
    Lit(Value),
    Var(String),
    Index(Box<Expr>, Box<Expr>),
    Arr(Vec<Expr>),
    Call(String, Vec<Expr>),
    Unary(&'static str, Box<Expr>),
    Bin(&'static str, Box<Expr>, Box<Expr>),
    Assign(&'static str, Box<Expr>, Box<Expr>),
    /// `++`/`--`, prefix when true.
    Step(&'static str, bool, Box<Expr>),
}

#[derive(Clone, Debug)]
enum Stmt {
    Expr(Expr, usize),
    If(Vec<(Expr, Vec<Stmt>)>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    Foreach(Vec<Stmt>),
    Break,
    Return(Option<Expr>),
    Shift,
}

struct Parser {
    toks: Vec<(Tok, usize)>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.at.min(self.toks.len() - 1)].0
    }
    fn line(&self) -> usize {
        self.toks[self.at.min(self.toks.len() - 1)].1
    }
    fn take(&mut self) -> Tok {
        let t = self.peek().clone();
        self.at += 1;
        t
    }
    fn expect(&mut self, op: &str) -> Result<(), String> {
        match self.take() {
            Tok::Op(o) if o == op => Ok(()),
            t => Err(format!("line {}: expected {op}, found {t:?}", self.line())),
        }
    }
    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek(), Tok::Name(n) if n == w)
    }
    /// Statements until one of `ends` (not consumed).
    fn block(&mut self, ends: &[&str]) -> Result<Vec<Stmt>, String> {
        let mut out = Vec::new();
        loop {
            while *self.peek() == Tok::Eos && self.at < self.toks.len() - 1 {
                self.at += 1;
            }
            if self.at >= self.toks.len() - 1 || ends.iter().any(|e| self.is_word(e)) {
                return Ok(out);
            }
            out.push(self.statement()?);
        }
    }
    fn statement(&mut self) -> Result<Stmt, String> {
        let line = self.line();
        let word = if let Tok::Name(n) = self.peek() { n.clone() } else { String::new() };
        match word.as_str() {
            "if" => {
                self.at += 1;
                let mut arms = Vec::new();
                self.expect("(")?;
                let c = self.expr()?;
                self.expect(")")?;
                arms.push((c, self.block(&["elseif", "else", "endif"])?));
                let mut otherwise = Vec::new();
                loop {
                    match self.take() {
                        Tok::Name(n) if n == "elseif" => {
                            self.expect("(")?;
                            let c = self.expr()?;
                            self.expect(")")?;
                            arms.push((c, self.block(&["elseif", "else", "endif"])?));
                        }
                        Tok::Name(n) if n == "else" => otherwise = self.block(&["endif"])?,
                        Tok::Name(n) if n == "endif" => break,
                        t => return Err(format!("line {line}: if without endif ({t:?})")),
                    }
                }
                Ok(Stmt::If(arms, otherwise))
            }
            "while" => {
                self.at += 1;
                self.expect("(")?;
                let c = self.expr()?;
                self.expect(")")?;
                let body = self.block(&["endloop"])?;
                self.at += 1;
                Ok(Stmt::While(c, body))
            }
            "foreach" => {
                self.at += 1;
                let body = self.block(&["endloop"])?;
                self.at += 1;
                Ok(Stmt::Foreach(body))
            }
            "break" => {
                self.at += 1;
                Ok(Stmt::Break)
            }
            "shift" => {
                self.at += 1;
                Ok(Stmt::Shift)
            }
            "return" => {
                self.at += 1;
                Ok(Stmt::Return(if *self.peek() == Tok::Eos { None } else { Some(self.expr()?) }))
            }
            _ => Ok(Stmt::Expr(self.expr()?, line)),
        }
    }
    fn expr(&mut self) -> Result<Expr, String> {
        let left = self.binary(0)?;
        if let Tok::Op(op @ ("=" | "+=" | "-=" | "*=" | "/=" | "%=")) = self.peek().clone() {
            self.at += 1;
            let right = self.expr()?;
            return Ok(Expr::Assign(op, Box::new(left), Box::new(right)));
        }
        Ok(left)
    }
    fn binary(&mut self, level: usize) -> Result<Expr, String> {
        const LEVELS: [&[&str]; 9] = [&["||"], &["&&"], &["|"], &["^"], &["&"], &["==", "!="], &["<", ">", "<=", ">="], &["+", "-"], &["*", "/", "%"]];
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut left = self.binary(level + 1)?;
        while let Tok::Op(op) = self.peek().clone() {
            if !LEVELS[level].contains(&op) {
                break;
            }
            self.at += 1;
            let right = self.binary(level + 1)?;
            left = Expr::Bin(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }
    fn unary(&mut self) -> Result<Expr, String> {
        match self.peek().clone() {
            Tok::Op(op @ ("!" | "-" | "~" | "+")) => {
                self.at += 1;
                Ok(Expr::Unary(op, Box::new(self.unary()?)))
            }
            Tok::Op(op @ ("++" | "--")) => {
                self.at += 1;
                Ok(Expr::Step(op, true, Box::new(self.unary()?)))
            }
            _ => self.postfix(),
        }
    }
    fn postfix(&mut self) -> Result<Expr, String> {
        let mut e = self.primary()?;
        loop {
            match self.peek().clone() {
                Tok::Op("[") => {
                    self.at += 1;
                    let i = self.expr()?;
                    self.expect("]")?;
                    e = Expr::Index(Box::new(e), Box::new(i));
                }
                Tok::Op(op @ ("++" | "--")) => {
                    self.at += 1;
                    e = Expr::Step(op, false, Box::new(e));
                }
                _ => return Ok(e),
            }
        }
    }
    fn primary(&mut self) -> Result<Expr, String> {
        let line = self.line();
        match self.take() {
            Tok::Int(i) => Ok(Expr::Lit(Value::Int(i))),
            Tok::Real(r) => Ok(Expr::Lit(Value::Real(r))),
            Tok::Uni(u) => Ok(Expr::Lit(Value::Unicode(u))),
            Tok::Str(s) => {
                // A string followed by ( calls a script file.
                if *self.peek() == Tok::Op("(") {
                    return Ok(Expr::Call(s, self.args()?));
                }
                Ok(Expr::Lit(Value::Str(s)))
            }
            Tok::Name(n) => {
                if *self.peek() == Tok::Op("(") {
                    return Ok(Expr::Call(n, self.args()?));
                }
                Ok(Expr::Var(n))
            }
            Tok::Op("(") => {
                let e = self.expr()?;
                self.expect(")")?;
                Ok(e)
            }
            Tok::Op("[") => {
                let mut items = Vec::new();
                while *self.peek() != Tok::Op("]") {
                    items.push(self.expr()?);
                    if *self.peek() == Tok::Op(",") {
                        self.at += 1;
                    }
                }
                self.at += 1;
                Ok(Expr::Arr(items))
            }
            t => Err(format!("line {line}: unexpected {t:?}")),
        }
    }
    fn args(&mut self) -> Result<Vec<Expr>, String> {
        self.expect("(")?;
        let mut out = Vec::new();
        while *self.peek() != Tok::Op(")") {
            out.push(self.expr()?);
            if *self.peek() == Tok::Op(",") {
                self.at += 1;
            } else if *self.peek() != Tok::Op(")") {
                return Err(format!("line {}: expected , or )", self.line()));
            }
        }
        self.at += 1;
        Ok(out)
    }
}

/// An open font with its selection (by glyph index).
pub struct Open {
    pub font: Font,
    pub selected: Vec<bool>,
    pub changed: bool,
    pub vars: HashMap<String, Value>,
    /// While MMChangeInstance edits a master: the blended font and the
    /// master's index, swapped back on MMChangeInstance(-1).
    pub mm_normal: Option<(Box<Font>, usize)>,
}

/// Everything a running script can reach: open fonts, the current one,
/// globals, the glyph clipboard, and what it printed.
#[derive(Default)]
pub struct Session {
    pub fonts: Vec<Open>,
    pub current: Option<usize>,
    pub globals: HashMap<String, Value>,
    pub clipboard: Vec<crate::font::Glyph>,
    pub output: String,
    /// Echo Print() to stdout as well (the command line does).
    pub echo: bool,
}

enum Flow {
    Next,
    Break,
    Return(Value),
}

struct Frame {
    args: Vec<Value>,
    /// Arguments the script assigned whole (`$1 = …`); the others are the
    /// caller's arrays, shared, and their changes go back.
    rebound: Vec<bool>,
    /// The shared array as it stood when its argument was rebound.
    shared: Vec<Option<Value>>,
    locals: HashMap<String, Value>,
    file: String,
}

impl Session {
    pub fn font(&mut self) -> Result<&mut Open, String> {
        let i = self.current.ok_or("there is no current font")?;
        Ok(&mut self.fonts[i])
    }

    /// Runs script text; `args` are `$0` (the script name) and `$1`….
    pub fn run(&mut self, src: &str, args: Vec<Value>) -> Result<Value, String> {
        self.run_frame(src, args).map(|(v, _)| v)
    }

    fn run_frame(&mut self, src: &str, args: Vec<Value>) -> Result<(Value, Frame), String> {
        let toks = lex(src)?;
        let mut p = Parser { toks, at: 0 };
        let program = p.block(&[])?;
        let n = args.len();
        let mut frame = Frame { file: args.first().map(Value::text).unwrap_or_default(), args, rebound: vec![false; n], shared: vec![None; n], locals: HashMap::new() };
        let v = match self.exec(&program, &mut frame)? {
            Flow::Return(v) => v,
            _ => Value::Void,
        };
        Ok((v, frame))
    }

    fn exec(&mut self, stmts: &[Stmt], f: &mut Frame) -> Result<Flow, String> {
        for s in stmts {
            let flow = match s {
                Stmt::Expr(e, line) => {
                    self.eval(e, f).map_err(|m| if m.starts_with("line ") { m } else { format!("line {line}: {m}") })?;
                    Flow::Next
                }
                Stmt::If(arms, otherwise) => {
                    let mut chosen = None;
                    for (c, body) in arms {
                        if self.eval(c, f)?.truthy() {
                            chosen = Some(body);
                            break;
                        }
                    }
                    self.exec(chosen.unwrap_or(otherwise), f)?
                }
                Stmt::While(c, body) => {
                    let mut out = Flow::Next;
                    while self.eval(c, f)?.truthy() {
                        match self.exec(body, f)? {
                            Flow::Break => break,
                            Flow::Return(v) => {
                                out = Flow::Return(v);
                                break;
                            }
                            Flow::Next => {}
                        }
                    }
                    out
                }
                Stmt::Foreach(body) => {
                    // Once per selected glyph, with only that glyph selected.
                    let saved = self.font()?.selected.clone();
                    let mut out = Flow::Next;
                    for (i, on) in saved.iter().enumerate() {
                        if !on {
                            continue;
                        }
                        let open = self.font()?;
                        open.selected = vec![false; open.font.glyphs.len()];
                        if i < open.selected.len() {
                            open.selected[i] = true;
                        }
                        match self.exec(body, f)? {
                            Flow::Break => break,
                            Flow::Return(v) => {
                                out = Flow::Return(v);
                                break;
                            }
                            Flow::Next => {}
                        }
                    }
                    if let Ok(open) = self.font() {
                        open.selected = saved;
                        open.selected.resize(open.font.glyphs.len(), false);
                    }
                    out
                }
                Stmt::Break => Flow::Break,
                Stmt::Return(e) => Flow::Return(match e {
                    Some(e) => self.eval(e, f)?,
                    None => Value::Void,
                }),
                Stmt::Shift => {
                    if f.args.len() > 1 {
                        f.args.remove(1);
                    }
                    Flow::Next
                }
            };
            if !matches!(flow, Flow::Next) {
                return Ok(flow);
            }
        }
        Ok(Flow::Next)
    }

    fn get(&mut self, name: &str, f: &Frame) -> Result<Value, String> {
        if let Some(rest) = name.strip_prefix('$') {
            if let Ok(n) = rest.parse::<usize>() {
                return f.args.get(n).cloned().ok_or_else(|| format!("${n}: there are only {} arguments", f.args.len().saturating_sub(1)));
            }
            return match rest {
                "argc" => Ok(Value::Int(f.args.len() as i64)),
                "argv" => Ok(Value::Arr(f.args.clone())),
                _ => builtins::font_variable(self, rest),
            };
        }
        if name.starts_with('@') {
            return self.font()?.vars.get(name).cloned().ok_or_else(|| format!("{name} is not set"));
        }
        if name.starts_with('_') {
            return self.globals.get(name).cloned().ok_or_else(|| format!("{name} is not set"));
        }
        f.locals.get(name).cloned().ok_or_else(|| format!("{name} is not set"))
    }

    fn set(&mut self, target: &Expr, v: Value, f: &mut Frame) -> Result<(), String> {
        match target {
            Expr::Var(name) if name.starts_with('@') => {
                self.font()?.vars.insert(name.clone(), v);
            }
            Expr::Var(name) if name.starts_with('_') => {
                self.globals.insert(name.clone(), v);
            }
            Expr::Var(name) if name[1..].parse::<usize>().is_ok() && name.starts_with('$') => {
                let n: usize = name[1..].parse().unwrap();
                if n >= f.args.len() {
                    return Err(format!("{name}: there are only {} arguments", f.args.len().saturating_sub(1)));
                }
                if !f.rebound[n] {
                    f.shared[n] = Some(f.args[n].clone());
                }
                f.args[n] = v;
                f.rebound[n] = true;
            }
            Expr::Var(name) if name.starts_with('$') => return builtins::set_font_variable(self, &name[1..], v),
            Expr::Var(name) => {
                f.locals.insert(name.clone(), v);
            }
            Expr::Index(arr, idx) => {
                let i = self.eval(idx, f)?.as_i64().ok_or("an array index must be a number")? as usize;
                let mut a = self.eval(arr, f)?;
                match &mut a {
                    Value::Arr(items) if i < items.len() => items[i] = v,
                    _ => return Err("index out of bounds".into()),
                }
                // An element of an argument changes the shared array, not the binding.
                match &**arr {
                    Expr::Var(name) if name.starts_with('$') && name[1..].parse::<usize>().is_ok() => {
                        let n: usize = name[1..].parse().unwrap();
                        f.args[n] = a;
                    }
                    _ => self.set(arr, a, f)?,
                }
            }
            _ => return Err("can only assign to a variable or an array element".into()),
        }
        Ok(())
    }

    fn eval(&mut self, e: &Expr, f: &mut Frame) -> Result<Value, String> {
        Ok(match e {
            Expr::Lit(v) => v.clone(),
            Expr::Var(n) => self.get(n, f)?,
            Expr::Arr(items) => Value::Arr(items.iter().map(|i| self.eval(i, f)).collect::<Result<_, _>>()?),
            Expr::Index(a, i) => {
                let (a, i) = (self.eval(a, f)?, self.eval(i, f)?.as_i64().ok_or("an array index must be a number")?);
                match a {
                    Value::Arr(items) => items.get(i as usize).cloned().ok_or("index out of bounds")?,
                    _ => return Err("only arrays can be indexed".into()),
                }
            }
            Expr::Call(name, args) => {
                let vals = args.iter().map(|a| self.eval(a, f)).collect::<Result<Vec<_>, _>>()?;
                if name.contains('/') || name.ends_with(".pe") || name.ends_with(".ff") {
                    // A script file, relative to the calling script.
                    let path = std::path::Path::new(&f.file).parent().map_or_else(|| std::path::PathBuf::from(name), |d| d.join(name));
                    let src = std::fs::read_to_string(&path).map_err(|e| format!("{name}: {e}"))?;
                    let mut call_args = vec![Value::Str(path.to_string_lossy().into_owned())];
                    call_args.extend(vals);
                    let (v, frame) = self.run_frame(&src, call_args)?;
                    // Arrays are passed by reference: changes come back to the caller's variables.
                    for (k, a) in args.iter().enumerate() {
                        let last = if frame.rebound[k + 1] { frame.shared[k + 1].clone() } else { Some(frame.args[k + 1].clone()) };
                        if let Some(v @ Value::Arr(_)) = last.filter(|_| matches!(a, Expr::Var(_) | Expr::Index(..))) {
                            self.set(a, v, f)?;
                        }
                    }
                    return Ok(v);
                }
                builtins::call(self, name, vals)?
            }
            Expr::Unary(op, x) => {
                let v = self.eval(x, f)?;
                match *op {
                    "!" => Value::Int(!v.truthy() as i64),
                    "~" => Value::Int(!v.as_i64().ok_or("~ needs an integer")?),
                    "+" => v,
                    _ => match v {
                        Value::Int(i) => Value::Int(-i),
                        Value::Real(r) => Value::Real(-r),
                        _ => return Err("- needs a number".into()),
                    },
                }
            }
            Expr::Bin(op, a, b) => {
                if *op == "&&" {
                    return Ok(Value::Int((self.eval(a, f)?.truthy() && self.eval(b, f)?.truthy()) as i64));
                }
                if *op == "||" {
                    return Ok(Value::Int((self.eval(a, f)?.truthy() || self.eval(b, f)?.truthy()) as i64));
                }
                let (x, y) = (self.eval(a, f)?, self.eval(b, f)?);
                binop(op, x, y)?
            }
            Expr::Assign(op, target, value) => {
                let v = self.eval(value, f)?;
                let v = if *op == "=" { v } else { binop(&op[..1], self.eval(target, f)?, v)? };
                self.set(target, v.clone(), f)?;
                v
            }
            Expr::Step(op, prefix, target) => {
                let old = self.eval(target, f)?;
                let new = binop(if *op == "++" { "+" } else { "-" }, old.clone(), Value::Int(1))?;
                self.set(target, new.clone(), f)?;
                if *prefix { new } else { old }
            }
        })
    }
}

fn binop(op: &str, x: Value, y: Value) -> Result<Value, String> {
    use Value::*;
    Ok(match (op, &x, &y) {
        ("+", Str(a), b) => Str(format!("{a}{}", b.text())),
        ("+", a, Str(b)) => Str(format!("{}{b}", a.text())),
        ("+", Arr(a), Arr(b)) => Arr([a.clone(), b.clone()].concat()),
        ("+", Arr(a), b) => Arr(a.iter().cloned().chain([b.clone()]).collect()),
        ("==", Str(a), Str(b)) => Int((a == b) as i64),
        ("!=", Str(a), Str(b)) => Int((a != b) as i64),
        ("<", Str(a), Str(b)) => Int((a < b) as i64),
        (">", Str(a), Str(b)) => Int((a > b) as i64),
        ("<=", Str(a), Str(b)) => Int((a <= b) as i64),
        (">=", Str(a), Str(b)) => Int((a >= b) as i64),
        _ => {
            let real = matches!(x, Real(_)) || matches!(y, Real(_));
            let (a, b) = (x.as_f64().ok_or_else(|| format!("{op} needs numbers, not {}", x.text()))?, y.as_f64().ok_or_else(|| format!("{op} needs numbers, not {}", y.text()))?);
            let num = |v: f64| if real { Real(v) } else { Int(v as i64) };
            match op {
                "+" => num(a + b),
                "-" => num(a - b),
                "*" => num(a * b),
                "/" if b == 0.0 => return Err("division by zero".into()),
                "/" => if real { Real(a / b) } else { Int((a as i64) / (b as i64)) },
                "%" if b == 0.0 => return Err("division by zero".into()),
                "%" => if real { Real(a % b) } else { Int((a as i64) % (b as i64)) },
                "==" => Int((a == b) as i64),
                "!=" => Int((a != b) as i64),
                "<" => Int((a < b) as i64),
                ">" => Int((a > b) as i64),
                "<=" => Int((a <= b) as i64),
                ">=" => Int((a >= b) as i64),
                "&" => Int(a as i64 & b as i64),
                "|" => Int(a as i64 | b as i64),
                "^" => Int(a as i64 ^ b as i64),
                _ => return Err(format!("unknown operator {op}")),
            }
        }
    })
}

/// Runs a script file with arguments, as `fontforge -script FILE ARGS`.
pub fn run_file(path: &std::path::Path, args: &[String]) -> Result<Session, String> {
    let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut s = Session { echo: true, ..Default::default() };
    let argv = std::iter::once(Value::Str(path.to_string_lossy().into_owned())).chain(args.iter().cloned().map(Value::Str)).collect();
    s.run(&src, argv)?;
    Ok(s)
}

#[cfg(test)]
mod tests;

/// FontForge's command line for scripts: `-script FILE ARGS`, `-c CODE
/// ARGS`, an optional `-lang=ff|py` before either, or a `.pe`/`.ff` file
/// given first. Returns the exit code when the arguments ask for a script,
/// `None` when they open the editor instead.
pub fn cli(args: &[String]) -> Option<i32> {
    let mut lang = None;
    let mut rest: &[String] = args;
    while let Some(first) = rest.first() {
        if let Some(l) = first.strip_prefix("-lang=") {
            lang = Some(l.to_string());
            rest = &rest[1..];
        } else if first == "-lang" {
            lang = rest.get(1).cloned();
            rest = rest.get(2..).unwrap_or(&[]);
        } else if first == "-quiet" || first == "-nosplash" {
            rest = &rest[1..];
        } else {
            break;
        }
    }
    let (source, file, extra): (String, String, &[String]) = match rest {
        [flag, code, extra @ ..] if flag == "-c" => (code.clone(), "-c".into(), extra),
        [flag, file, extra @ ..] if flag == "-script" => (std::fs::read_to_string(file).unwrap_or_else(|e| format!("Error(\"{file}: {e}\")")), file.clone(), extra),
        [file, extra @ ..] if file.ends_with(".pe") || file.ends_with(".ff") || file.ends_with(".py") && lang.is_none() => (std::fs::read_to_string(file).unwrap_or_default(), file.clone(), extra),
        _ => return None,
    };
    let python = lang.as_deref() == Some("py") || file.ends_with(".py");
    if python {
        return Some(crate::python_cli(&file, &source, extra));
    }
    let mut s = Session { echo: true, ..Default::default() };
    let argv = std::iter::once(Value::Str(file)).chain(extra.iter().cloned().map(Value::Str)).collect();
    match s.run(&source, argv) {
        Ok(_) => Some(0),
        Err(e) => match e.split("__quit__").nth(1) {
            Some(code) => Some(code.parse().unwrap_or(0)),
            None => {
                eprintln!("{e}");
                Some(1)
            }
        },
    }
}

/// C's "%g": six significant digits, trailing zeros dropped, exponent form
/// below 1e-4 or from 1e6.
pub fn format_g(v: f64) -> String {
    format_g_prec(v, 6)
}

/// C's "%.Pg": `p` significant digits, trailing zeros dropped, exponent
/// form below 1e-4 or from 10^p.
pub fn format_g_prec(v: f64, p: usize) -> String {
    if v == 0.0 {
        return if v.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    if !v.is_finite() {
        return if v.is_nan() { "nan".into() } else if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let exp = v.abs().log10().floor() as i32;
    // Rounding to six digits can carry into the next power of ten.
    let e = format!("{:.*e}", p - 1, v);
    let exp = e.split('e').nth(1).and_then(|x| x.parse::<i32>().ok()).unwrap_or(exp);
    let trim = |s: String| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    if exp < -4 || exp >= p as i32 {
        let (m, x) = e.split_once('e').unwrap();
        let m = trim(m.to_string());
        let x: i32 = x.parse().unwrap_or(0);
        format!("{m}e{}{:02}", if x < 0 { '-' } else { '+' }, x.abs())
    } else {
        trim(format!("{:.*}", (p as i32 - 1 - exp).max(0) as usize, v))
    }
}
