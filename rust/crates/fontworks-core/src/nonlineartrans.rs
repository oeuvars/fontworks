//! FontForge's non-linear transform (`nonlineartrans.c`): the expression
//! language, and SplineSetNLTrans, which moves each point by the
//! expressions and refits every spline to 20 transformed samples of the
//! old one.

use super::{Bp, FitPoint, Pid, Pt, Splines};
use crate::font::Glyph;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    X,
    Y,
    Value,
    Negate,
    Not,
    Log,
    Exp,
    Sqrt,
    Sin,
    Cos,
    Tan,
    Abs,
    Rint,
    Floor,
    Ceil,
    Pow,
    Atan2,
    Times,
    Div,
    Mod,
    Add,
    Sub,
    Eq,
    Ne,
    Le,
    Lt,
    Gt,
    Ge,
    And,
    Or,
    If,
}

/// gettoken's results: an operator, one of `( ) : ,`, or the end.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tok {
    Op(Op),
    Ch(u8),
    End,
}

const BUILTINS: [(&str, Op); 13] = [
    ("x", Op::X),
    ("y", Op::Y),
    ("log", Op::Log),
    ("exp", Op::Exp),
    ("sqrt", Op::Sqrt),
    ("sin", Op::Sin),
    ("cos", Op::Cos),
    ("tan", Op::Tan),
    ("atan2", Op::Atan2),
    ("abs", Op::Abs),
    ("rint", Op::Rint),
    ("floor", Op::Floor),
    ("ceil", Op::Ceil),
];

/// A parsed expression.
#[derive(Clone, Debug)]
pub struct Expr {
    op: Op,
    op1: Option<Box<Expr>>,
    op2: Option<Box<Expr>>,
    op3: Option<Box<Expr>>,
    value: f64,
}

impl Expr {
    fn new(op: Op) -> Expr {
        Expr { op, op1: None, op2: None, op3: None, value: 0.0 }
    }
}

struct Parser<'a> {
    s: &'a [u8],
    cur: usize,
    backed: Option<(Tok, f64)>,
    errors: Vec<String>,
}

/// strtod on what follows: decimal with exponent, or `0x` hex. Returns
/// the value and the bytes used (0 when nothing parses).
fn strtod(s: &[u8]) -> (f64, usize) {
    if s.len() > 2 && s[0] == b'0' && (s[1] == b'x' || s[1] == b'X') && (s[2].is_ascii_hexdigit() || (s[2] == b'.' && s.get(3).is_some_and(u8::is_ascii_hexdigit))) {
        let mut i = 2;
        let mut v = 0.0f64;
        while i < s.len() && s[i].is_ascii_hexdigit() {
            v = v * 16.0 + (s[i] as char).to_digit(16).unwrap_or(0) as f64;
            i += 1;
        }
        if i < s.len() && s[i] == b'.' {
            i += 1;
            let mut scale = 1.0 / 16.0;
            while i < s.len() && s[i].is_ascii_hexdigit() {
                v += (s[i] as char).to_digit(16).unwrap_or(0) as f64 * scale;
                scale /= 16.0;
                i += 1;
            }
        }
        if i < s.len() && (s[i] == b'p' || s[i] == b'P') {
            let mut j = i + 1;
            let neg = j < s.len() && s[j] == b'-';
            if j < s.len() && (s[j] == b'-' || s[j] == b'+') {
                j += 1;
            }
            let start = j;
            while j < s.len() && s[j].is_ascii_digit() {
                j += 1;
            }
            if j > start {
                let e: i32 = std::str::from_utf8(&s[start..j]).ok().and_then(|t| t.parse().ok()).unwrap_or(0);
                v *= 2f64.powi(if neg { -e } else { e });
                i = j;
            }
        }
        return (v, i);
    }
    let mut i = 0;
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i;
    if i < s.len() && s[i] == b'.' {
        i += 1;
        while i < s.len() && s[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i == 0 || (int_digits == 0 && i == 1) {
        return (0.0, 0);
    }
    if i < s.len() && (s[i] == b'e' || s[i] == b'E') {
        let mut j = i + 1;
        if j < s.len() && (s[j] == b'-' || s[j] == b'+') {
            j += 1;
        }
        let start = j;
        while j < s.len() && s[j].is_ascii_digit() {
            j += 1;
        }
        if j > start {
            i = j;
        }
    }
    let v = std::str::from_utf8(&s[..i]).ok().and_then(|t| t.parse().ok()).unwrap_or(0.0);
    (v, i)
}

impl Parser<'_> {
    fn at(&self, i: usize) -> u8 {
        self.s.get(i).copied().unwrap_or(0)
    }
    fn rest(&self) -> String {
        String::from_utf8_lossy(&self.s[self.cur.min(self.s.len())..]).into_owned()
    }
    /// ff_post_error with no window prints the message at once.
    fn error(&mut self, msg: String) {
        eprintln!("{msg}");
        self.errors.push(msg);
    }

    fn gettoken(&mut self) -> (Tok, f64) {
        if let Some(b) = self.backed.take() {
            return b;
        }
        let mut ch;
        loop {
            ch = self.at(self.cur);
            self.cur += 1;
            if ch != b' ' {
                break;
            }
        }
        if ch.is_ascii_digit() || ch == b'.' {
            self.cur -= 1;
            let (v, n) = strtod(&self.s[self.cur..]);
            self.cur += n;
            return (Tok::Op(Op::Value), v);
        }
        if ch.is_ascii_alphabetic() {
            let mut name = vec![ch];
            while self.at(self.cur).is_ascii_alphanumeric() {
                if name.len() < 39 {
                    name.push(self.at(self.cur));
                }
                self.cur += 1;
            }
            let name = String::from_utf8_lossy(&name).into_owned();
            if let Some((_, op)) = BUILTINS.iter().find(|(n, _)| *n == name) {
                return (Tok::Op(*op), 0.0);
            }
            let rest = self.rest();
            self.error(format!("Bad token \"{name:.30}\"\nnear ...{rest:>40}"));
            loop {
                ch = self.at(self.cur);
                self.cur += 1;
                if ch != b' ' {
                    break;
                }
            }
            if ch == b'(' {
                return (Tok::Op(Op::Abs), 0.0);
            }
            return (Tok::Op(Op::Value), 0.0);
        }
        let two = |p: &mut Parser, next: u8, yes: Op, no: Op| {
            if p.at(p.cur) == next {
                p.cur += 1;
                yes
            } else {
                no
            }
        };
        let op = match ch {
            0 => {
                self.cur -= 1;
                return (Tok::End, 0.0);
            }
            b'!' => two(self, b'=', Op::Ne, Op::Not),
            b'-' => Op::Sub,
            b'+' => Op::Add,
            b'*' => Op::Times,
            b'/' => Op::Div,
            b'%' => Op::Mod,
            b'^' => Op::Pow,
            b'>' => two(self, b'=', Op::Ge, Op::Gt),
            b'<' => two(self, b'=', Op::Le, Op::Lt),
            b'=' | b'|' | b'&' => {
                let (want, op) = match ch {
                    b'=' => ("==", Op::Eq),
                    b'|' => ("||", Op::Or),
                    _ => ("&&", Op::And),
                };
                if self.at(self.cur) == ch {
                    self.cur += 1;
                } else {
                    let rest = self.rest();
                    self.error(format!("Bad token. Expected \"{want}\" got \"{}\"\nnear ...{rest:>40}", ch as char));
                }
                op
            }
            b'?' => Op::If,
            b'(' | b')' | b':' | b',' => return (Tok::Ch(ch), 0.0),
            _ => {
                let rest = self.rest();
                self.error(format!("Bad token. got \"{}\"\nnear ...{rest:>40}", ch as char));
                return (Tok::Op(Op::Value), 0.0);
            }
        };
        (Tok::Op(op), 0.0)
    }

    fn backup(&mut self, t: (Tok, f64)) {
        if self.backed.is_some() {
            let rest = self.rest();
            self.error(format!("Attempt to back up twice.\nnear ...{rest}\n"));
        }
        self.backed = Some(t);
    }

    fn expect(&mut self, want: u8) -> (Tok, f64) {
        let t = self.gettoken();
        if t.0 != Tok::Ch(want) {
            let rest = self.rest();
            self.error(format!("Bad token. Expected \"{}\"\nnear ...{rest:>40}", want as char));
        }
        t
    }

    fn gete0(&mut self) -> Expr {
        let (tok, val) = self.gettoken();
        match tok {
            Tok::Op(op @ (Op::Value | Op::X | Op::Y)) => Expr { value: val, ..Expr::new(op) },
            Tok::Ch(b'(') => {
                let ret = self.getexpr();
                self.expect(b')');
                ret
            }
            Tok::Op(op @ (Op::Log | Op::Exp | Op::Sqrt | Op::Sin | Op::Cos | Op::Tan | Op::Atan2 | Op::Abs | Op::Rint | Op::Floor | Op::Ceil)) => {
                let mut ret = Expr::new(op);
                self.expect(b'(');
                ret.op1 = Some(Box::new(self.getexpr()));
                let (mut t, _) = self.gettoken();
                if op == Op::Atan2 {
                    if t != Tok::Ch(b',') {
                        // FontForge reports this one without failing the parse.
                        let rest = self.rest();
                        self.errors_soft(format!("Bad token. Expected \",\"\nnear ...{rest:>40}"));
                    }
                    ret.op2 = Some(Box::new(self.getexpr()));
                    t = self.gettoken().0;
                }
                if t != Tok::Ch(b')') {
                    let rest = self.rest();
                    self.error(format!("Bad token. Expected \")\"\nnear ...{rest:>40}"));
                }
                ret
            }
            // A unary plus is ignored.
            Tok::Op(Op::Add) => self.gete0(),
            // FontForge builds unary minus as a subtraction with no right
            // operand, which crashes it when evaluated; this evaluates it as
            // the negation it means.
            Tok::Op(op @ (Op::Sub | Op::Not)) => {
                let mut ret = Expr::new(if op == Op::Sub { Op::Negate } else { op });
                ret.op1 = Some(Box::new(self.gete0()));
                ret
            }
            _ => {
                let rest = self.rest();
                self.error(format!("Unexpected token.\nbefore ...{rest:>40}"));
                Expr { value: val, ..Expr::new(Op::Value) }
            }
        }
    }

    fn errors_soft(&mut self, msg: String) {
        eprintln!("{msg}");
    }

    fn binary(&mut self, ops: &[Op], next: fn(&mut Self) -> Expr) -> Expr {
        let mut op1 = next(self);
        let mut t = self.gettoken();
        while let Tok::Op(op) = t.0 {
            if !ops.contains(&op) {
                break;
            }
            let mut ret = Expr::new(op);
            ret.op1 = Some(Box::new(op1));
            ret.op2 = Some(Box::new(next(self)));
            op1 = ret;
            t = self.gettoken();
        }
        self.backup(t);
        op1
    }
    fn gete1(&mut self) -> Expr {
        self.binary(&[Op::Pow], Self::gete0)
    }
    fn gete2(&mut self) -> Expr {
        self.binary(&[Op::Times, Op::Div, Op::Mod], Self::gete1)
    }
    fn gete3(&mut self) -> Expr {
        self.binary(&[Op::Add, Op::Sub], Self::gete2)
    }
    fn gete4(&mut self) -> Expr {
        self.binary(&[Op::Eq, Op::Ne, Op::Lt, Op::Le, Op::Gt, Op::Ge], Self::gete3)
    }
    fn gete5(&mut self) -> Expr {
        self.binary(&[Op::And, Op::Or], Self::gete4)
    }
    fn getexpr(&mut self) -> Expr {
        let op1 = self.gete5();
        let t = self.gettoken();
        if t.0 == Tok::Op(Op::If) {
            let mut ret = Expr::new(Op::If);
            ret.op1 = Some(Box::new(op1));
            ret.op2 = Some(Box::new(self.getexpr()));
            self.expect(b':');
            ret.op3 = Some(Box::new(self.getexpr()));
            return ret;
        }
        self.backup(t);
        op1
    }
}

/// nlt_parseexpr: the expression, or FontForge's error messages.
pub fn parse(s: &str) -> Result<Expr, String> {
    let mut p = Parser { s: s.as_bytes(), cur: 0, backed: None, errors: Vec::new() };
    let ret = p.getexpr();
    if p.cur < p.s.len() {
        let rest = p.rest();
        p.error(format!("Unexpected token after expression end.\nbefore ...{rest:>40}"));
    }
    if p.errors.is_empty() {
        Ok(ret)
    } else {
        Err(p.errors.join("\n"))
    }
}

/// The values an expression sees, and the glyph named in its errors.
pub struct Ctx<'a> {
    pub x: f64,
    pub y: f64,
    pub name: &'a str,
    pub xe: &'a Expr,
    pub ye: &'a Expr,
    /// `c->pov_func`: a point function used instead of the expressions.
    pub pov: Option<&'a dyn Fn(f64, f64) -> (f64, f64)>,
}

impl Ctx<'_> {
    fn eval(&self, e: &Expr) -> f64 {
        let ev = |o: &Option<Box<Expr>>| o.as_deref().map_or(0.0, |e| self.eval(e));
        match e.op {
            Op::Value => e.value,
            Op::X => self.x,
            Op::Y => self.y,
            Op::Negate => -ev(&e.op1),
            Op::Not => (ev(&e.op1) == 0.0) as i32 as f64,
            Op::Log | Op::Exp | Op::Sqrt | Op::Sin | Op::Cos | Op::Tan | Op::Abs | Op::Rint | Op::Floor | Op::Ceil => {
                let v = ev(&e.op1);
                match e.op {
                    Op::Log if v <= 0.0 => {
                        eprintln!("Attempt to take logarithm of {} in {:.30}", crate::ffscript::format_g(v), self.name);
                        0.0
                    }
                    Op::Log => v.ln(),
                    Op::Sqrt if v < 0.0 => {
                        eprintln!("Attempt to take the square root of {} in {:.30}", crate::ffscript::format_g(v), self.name);
                        0.0
                    }
                    Op::Sqrt => v.sqrt(),
                    Op::Exp => v.exp(),
                    Op::Sin => v.sin(),
                    Op::Cos => v.cos(),
                    Op::Tan => v.tan(),
                    Op::Abs => {
                        if v < 0.0 {
                            -v
                        } else {
                            v
                        }
                    }
                    Op::Rint => crate::autowidth::rint(v),
                    Op::Floor => v.floor(),
                    _ => v.ceil(),
                }
            }
            Op::Atan2 => ev(&e.op1).atan2(ev(&e.op2)),
            Op::Pow => ev(&e.op1).powf(ev(&e.op2)),
            Op::Times => ev(&e.op1) * ev(&e.op2),
            Op::Div | Op::Mod => {
                let v2 = ev(&e.op2);
                if v2 == 0.0 {
                    eprintln!("Attempt to divide by 0 in {:.30}", self.name);
                    return 0.0;
                }
                if e.op == Op::Div {
                    ev(&e.op1) / v2
                } else {
                    ev(&e.op1) % v2
                }
            }
            Op::Add => ev(&e.op1) + ev(&e.op2),
            Op::Sub => ev(&e.op1) - ev(&e.op2),
            Op::Eq => (ev(&e.op1) == ev(&e.op2)) as i32 as f64,
            Op::Ne => (ev(&e.op1) != ev(&e.op2)) as i32 as f64,
            Op::Le => (ev(&e.op1) <= ev(&e.op2)) as i32 as f64,
            Op::Lt => (ev(&e.op1) < ev(&e.op2)) as i32 as f64,
            Op::Ge => (ev(&e.op1) >= ev(&e.op2)) as i32 as f64,
            Op::Gt => (ev(&e.op1) > ev(&e.op2)) as i32 as f64,
            // FontForge tests the left operand twice for && and ||, so
            // both come down to whether the left one is nonzero.
            Op::And => {
                if ev(&e.op1) == 0.0 {
                    0.0
                } else {
                    (ev(&e.op1) != 0.0) as i32 as f64
                }
            }
            Op::Or => {
                if ev(&e.op1) != 0.0 {
                    1.0
                } else {
                    (ev(&e.op1) != 0.0) as i32 as f64
                }
            }
            Op::If => {
                if ev(&e.op1) != 0.0 {
                    ev(&e.op2)
                } else {
                    ev(&e.op3)
                }
            }
        }
    }

    /// NL_expr: NaN becomes 0 and values clamp to the 16-bit range.
    fn nl(&self, e: &Expr) -> f64 {
        let v = self.eval(e);
        if v.is_nan() {
            0.0
        } else if v >= 32768.0 {
            32767.0
        } else if v < -32768.0 {
            -32768.0
        } else {
            v
        }
    }

    /// Both expressions at (x, y).
    pub fn apply(&mut self, x: f64, y: f64) -> (f64, f64) {
        if let Some(f) = self.pov {
            return f(x, y);
        }
        self.x = x;
        self.y = y;
        (self.nl(self.xe), self.nl(self.ye))
    }
}

impl Splines {
    /// A copy of the point with no splines.
    fn nl_copy(&mut self, sp: Pid) -> Pid {
        let mut p = self.p[sp].clone();
        p.next = None;
        p.prev = None;
        self.p.push(p);
        self.p.len() - 1
    }

    /// NLTransPoint. `links` is the point whose splines say whether it is
    /// order 2 (FontForge checks the copy, which still has the old links
    /// except for the first point).
    fn nl_point(&mut self, sp: Pid, links: Option<Pid>, c: &mut Ctx) {
        let old = self.p[sp].me;
        let order2 = links.is_some_and(|l| {
            let p = &self.p[l];
            p.next.is_some_and(|s| self.s[s].order2) || p.prev.is_some_and(|s| self.s[s].order2)
        });
        let (x, y) = c.apply(old.x, old.y);
        self.p[sp].me = Bp::new(x, y);
        if order2 {
            let pc = self.p[sp].prevcp;
            let (x, y) = c.apply(pc.x, pc.y);
            self.p[sp].prevcp = Bp::new(x, y);
            let nc = self.p[sp].nextcp;
            let (x, y) = c.apply(nc.x, nc.y);
            self.p[sp].nextcp = Bp::new(x, y);
            return;
        }
        let (dx, dy) = c.apply(old.x + 1.0, old.y + 1.0);
        let me = self.p[sp].me;
        let delta = Bp::new(dx - me.x, dy - me.y);
        let p = &mut self.p[sp];
        p.prevcp = Bp::new((p.prevcp.x - old.x) * delta.x + me.x, (p.prevcp.y - old.y) * delta.y + me.y);
        p.nextcp = Bp::new((p.nextcp.x - old.x) * delta.x + me.x, (p.nextcp.y - old.y) * delta.y + me.y);
    }

    /// SPSmoothJoint.
    fn smooth_joint(&mut self, sp: Pid) {
        let p = self.p[sp].clone();
        if p.prev.is_none() || p.next.is_none() || p.pointtype == Pt::Corner {
            return;
        }
        let (prev, next) = (p.prev.unwrap(), p.next.unwrap());
        if (p.pointtype == Pt::Curve || p.pointtype == Pt::HvCurve) && !p.nonextcp && !p.noprevcp {
            let mut unitn = p.nextcp.sub(p.me);
            let len = unitn.norm();
            if len == 0.0 {
                return;
            }
            unitn = Bp::new(unitn.x / len, unitn.y / len);
            let mut unitp = p.me.sub(p.prevcp);
            let len = unitp.norm();
            if len == 0.0 {
                return;
            }
            unitp = Bp::new(unitp.x / len, unitp.y / len);
            let dotn = unitp.y * (p.nextcp.x - p.me.x) - unitp.x * (p.nextcp.y - p.me.y);
            let dotp = unitn.y * (p.me.x - p.prevcp.x) - unitn.x * (p.me.y - p.prevcp.y);
            let q = &mut self.p[sp];
            q.nextcp.x -= dotn * unitp.y / 2.0;
            q.nextcp.y -= -dotn * unitp.x / 2.0;
            q.prevcp.x += dotp * unitn.y / 2.0;
            q.prevcp.y += -dotp * unitn.x / 2.0;
            self.refigure(prev);
            self.refigure(next);
        }
        let p = self.p[sp].clone();
        if p.pointtype == Pt::Tangent && !p.nonextcp {
            let from = self.p[self.s[prev].from].me;
            let unitp = p.me.sub(from);
            let len = unitp.norm();
            if len != 0.0 {
                let unitp = Bp::new(unitp.x / len, unitp.y / len);
                let dot = unitp.y * (p.nextcp.x - p.me.x) - unitp.x * (p.nextcp.y - p.me.y);
                let q = &mut self.p[sp];
                q.nextcp.x -= dot * unitp.y;
                q.nextcp.y -= -dot * unitp.x;
                self.refigure(next);
            }
        }
        let p = self.p[sp].clone();
        if p.pointtype == Pt::Tangent && !p.noprevcp {
            let unitn = p.nextcp.sub(p.me);
            let len = unitn.norm();
            if len != 0.0 {
                let unitn = Bp::new(unitn.x / len, unitn.y / len);
                let dot = unitn.y * (p.me.x - p.prevcp.x) - unitn.x * (p.me.y - p.prevcp.y);
                let q = &mut self.p[sp];
                q.prevcp.x += dot * unitn.y;
                q.prevcp.y += -dot * unitn.x;
                self.refigure(prev);
            }
        }
    }

    /// SplineSetNLTrans on spline set `si`.
    fn nl_trans_set(&mut self, si: usize, c: &mut Ctx, everything: bool) {
        let ss = self.set(si);
        let first = self.nl_copy(ss.first);
        let mut last = first;
        if everything || self.p[first].selected {
            self.nl_point(first, None, c);
        }
        if self.p[ss.first].next.is_some() {
            let mut sp = self.nto(ss.first);
            loop {
                let next = self.nl_copy(sp);
                if everything || self.p[next].selected {
                    self.nl_point(next, Some(sp), c);
                }
                if everything || (self.p[next].selected && self.p[last].selected) {
                    let old = self.p[sp].prev.expect("spline");
                    let [xsp, ysp] = self.s[old].s;
                    let mut mids = [FitPoint::default(); 20];
                    for (i, m) in mids.iter_mut().enumerate() {
                        let t = (i + 1) as f64 / 21.0;
                        let (x, y) = c.apply(xsp.at(t), ysp.at(t));
                        *m = FitPoint { p: Bp::new(x, y), t, ..Default::default() };
                    }
                    if self.s[old].order2 {
                        self.approx_points(last, next, &mids, false);
                    } else {
                        self.approx_slopes_mt(last, next, &mids, false, true);
                    }
                } else {
                    self.make3(last, next);
                }
                last = next;
                if sp == ss.first {
                    break;
                }
                if self.p[sp].next.is_none() {
                    break;
                }
                sp = self.nto(sp);
            }
            if self.p[ss.first].prev.is_some() {
                let l = self.p[last].clone();
                self.p[first].prev = l.prev;
                self.p[first].prevcp = l.prevcp;
                self.p[first].noprevcp = l.noprevcp;
                let pv = l.prev.expect("closing spline");
                self.s[pv].to = first;
                last = first;
            }
            let mut n = first;
            loop {
                if self.p[n].next.is_none() {
                    break;
                }
                if everything || self.p[n].selected {
                    self.smooth_joint(n);
                }
                n = self.nto(n);
                if n == first {
                    break;
                }
            }
        }
        *self.set_mut(si) = super::Ss { first, last };
    }
}

/// The two expressions, parsed; Err carries FontForge's messages.
pub fn parse_pair(x: &str, y: &str) -> Result<(Expr, Expr), String> {
    Ok((parse(x)?, parse(y)?))
}

/// SplineSetNLTrans over the glyph's contours: every point when
/// `everything`, else only the selected ones (SSNLTrans, as a Python
/// layer runs it).
pub fn trans_contours(g: &mut Glyph, order2: bool, xe: &Expr, ye: &Expr, everything: bool) {
    let name = g.name.clone();
    super::run(g, order2, |sp| {
        let mut c = Ctx { x: 0.0, y: 0.0, name: &name, xe, ye, pov: None };
        (0..sp.sets.len()).for_each(|si| {
            if sp.sets[si].is_some() {
                sp.nl_trans_set(si, &mut c, everything)
            }
        });
    });
}

/// _SCNLTrans on one layer of a glyph: contours, reference offsets and
/// anchors. `only_layer` is FontForge's early return for a glyph with an
/// empty foreground in a font with no other layers.
pub fn trans_glyph(g: &mut Glyph, order2: bool, xe: &Expr, ye: &Expr, only_layer: bool) {
    if only_layer && g.contours.is_empty() && g.components.is_empty() {
        return;
    }
    trans_contours(g, order2, xe, ye, true);
    let name = g.name.clone();
    let mut c = Ctx { x: 0.0, y: 0.0, name: &name, xe, ye, pov: None };
    for r in &mut g.components {
        let (x, y) = c.apply(r.transform[4], r.transform[5]);
        r.transform[4] = x;
        r.transform[5] = y;
    }
    for a in &mut g.anchors {
        let (x, y) = c.apply(a.x, a.y);
        a.x = x;
        a.y = y;
    }
}

/// FontForge's `sc->layer_cnt==ly_fore+1`: no layers beyond background
/// and foreground.
pub fn two_layers(f: &crate::font::Font) -> bool {
    f.layer_names().iter().all(|n| n == crate::BACKGROUND)
}

// ------------------------------------------------------------ point of view

/// `enum origins` as FVPointOfView reads it (`or_lastpress` counts as 0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Zero,
    Center,
    Value,
}

/// `struct pov_data`.
#[derive(Clone, Copy, Debug)]
pub struct Pov {
    pub xorigin: Origin,
    pub yorigin: Origin,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub direction: f64,
    pub tilt: f64,
    pub d: f64,
}

/// `BpPoV`.
fn bp_pov(pov: &Pov, sintilt: f64, x: f64, y: f64) -> (f64, f64) {
    let z = y.mul_add(sintilt, pov.z);
    let div = z / pov.d;
    if z < 0.000001 && z > -0.000001 {
        return (if x < 0.0 { 32768.0 } else { 32767.0 }, if y < 0.0 { 32768.0 } else { 32767.0 });
    }
    let clamp = |v: f64| if v > 32767.0 { 32767.0 } else if v < -32768.0 { -32768.0 } else { v };
    (clamp(x / div), clamp(y / div))
}

impl Splines {
    /// `SPAverageCps`.
    fn average_cps(&mut self, sp: Pid) {
        let p = self.p[sp].clone();
        let (Some(prev), Some(next)) = (p.prev, p.next) else { return };
        let len = |a: Bp, b: Bp| (a.y - b.y).mul_add(a.y - b.y, (a.x - b.x) * (a.x - b.x)).sqrt();
        if p.pointtype == Pt::Curve || p.pointtype == Pt::HvCurve {
            let pf = self.p[self.s[prev].from].me;
            let nt = self.p[self.s[next].to].me;
            let mut pangle = if p.noprevcp { (p.me.y - pf.y).atan2(p.me.x - pf.x) } else { (p.me.y - p.prevcp.y).atan2(p.me.x - p.prevcp.x) };
            let mut nangle = if p.nonextcp { (nt.y - p.me.y).atan2(nt.x - p.me.x) } else { (p.nextcp.y - p.me.y).atan2(p.nextcp.x - p.me.x) };
            const FF_PI: f64 = 3.141_592_653_589_793_2;
            if pangle < 0.0 && nangle > 0.0 && nangle - pangle >= FF_PI - 6e-8 {
                pangle += 2.0 * FF_PI;
            } else if pangle > 0.0 && nangle < 0.0 && pangle - nangle >= FF_PI - 6e-8 {
                nangle += 2.0 * FF_PI;
            }
            let angle = (nangle + pangle) / 2.0;
            let plen = -len(p.me, p.prevcp);
            let nlen = len(p.nextcp, p.me);
            let (c, s) = (angle.cos(), angle.sin());
            let q = &mut self.p[sp];
            q.nextcp = Bp::new(c.mul_add(nlen, p.me.x), s.mul_add(nlen, p.me.y));
            q.prevcp = Bp::new(c.mul_add(plen, p.me.x), s.mul_add(plen, p.me.y));
            self.refigure(prev);
            self.refigure(next);
        } else if p.pointtype == Pt::Tangent {
            if !p.noprevcp {
                let nt = self.p[self.s[next].to].me;
                let nangle = (nt.y - p.me.y).atan2(nt.x - p.me.x);
                let plen = -len(p.me, p.prevcp);
                let (c, s) = (nangle.cos(), nangle.sin());
                self.p[sp].prevcp = Bp::new(c.mul_add(plen, p.me.x), s.mul_add(plen, p.me.y));
                self.refigure(prev);
            }
            if !p.nonextcp {
                let pf = self.p[self.s[prev].from].me;
                let pangle = (p.me.y - pf.y).atan2(p.me.x - pf.x);
                let nlen = len(p.nextcp, p.me);
                let (c, s) = (pangle.cos(), pangle.sin());
                self.p[sp].nextcp = Bp::new(c.mul_add(nlen, p.me.x), s.mul_add(nlen, p.me.y));
                self.refigure(next);
            }
        }
    }
}

/// `SPLPoV` on every contour of a glyph (not only selected points).
pub fn pov_contours(g: &mut Glyph, order2: bool, pov: &Pov) {
    if pov.z == 0.0 || g.contours.is_empty() {
        return;
    }
    let name = g.name.clone();
    let (si, co) = (pov.direction.sin(), pov.direction.cos());
    super::run(g, order2, |sp| {
        let live = |sp: &Splines| sp.sets.iter().flatten().copied().collect::<Vec<_>>();
        let sets = live(sp);
        sp.transform_trim(&sets, &[co, si, -si, co, -pov.x, -pov.y]);
        if pov.d == 0.0 || pov.tilt == 0.0 {
            let k = pov.d / pov.z;
            sp.transform_trim(&sets, &[k, 0.0, 0.0, k, 0.0, 0.0]);
            return;
        }
        let sintilt = pov.tilt.sin();
        let f = |x: f64, y: f64| bp_pov(pov, sintilt, x, y);
        let dummy = Expr::new(Op::Value);
        let mut c = Ctx { x: 0.0, y: 0.0, name: &name, xe: &dummy, ye: &dummy, pov: Some(&f) };
        for i in 0..sp.sets.len() {
            if sp.sets[i].is_some() {
                sp.nl_trans_set(i, &mut c, true);
            }
        }
        for ss in live(sp) {
            for p in sp.set_points(ss) {
                sp.average_cps(p);
            }
        }
        let sets = live(sp);
        sp.transform_trim(&sets, &[co, -si, si, co, pov.x, pov.y]);
    });
}

/// `FVPointOfView` on the selected glyphs' foregrounds.
pub fn point_of_view(font: &mut crate::font::Font, selected: &[bool], pov: &mut Pov) {
    let order2 = crate::order2::is_quadratic_font(font);
    for i in 0..font.glyphs.len() {
        if !selected.get(i).copied().unwrap_or(false) {
            continue;
        }
        let (mut ox, mut oy) = (0.0, 0.0);
        if pov.xorigin == Origin::Center || pov.yorigin == Origin::Center {
            let (x0, y0, x1, y1) = font.exact_bounds(i).unwrap_or_default();
            ox = (x0 + x1) / 2.0;
            oy = (y0 + y1) / 2.0;
        }
        if pov.xorigin != Origin::Value {
            pov.x = ox;
        }
        if pov.yorigin != Origin::Value {
            pov.y = oy;
        }
        let p = *pov;
        let g = &mut font.glyphs[i];
        pov_contours(g, order2, &p);
        g.mark_changed();
    }
}

/// `CVYPerspective`: x moves toward the vanishing point as y rises.
pub fn y_perspective(g: &mut Glyph, order2: bool, x_vanish: f64, y_vanish: f64) {
    if y_vanish == 0.0 || g.contours.is_empty() {
        return;
    }
    let name = g.name.clone();
    let f = |x: f64, y: f64| (((y_vanish - y) / y_vanish).mul_add(x - x_vanish, x_vanish), y);
    let dummy = Expr::new(Op::Value);
    super::run(g, order2, |sp| {
        let mut c = Ctx { x: 0.0, y: 0.0, name: &name, xe: &dummy, ye: &dummy, pov: Some(&f) };
        for i in 0..sp.sets.len() {
            if sp.sets[i].is_some() {
                sp.nl_trans_set(i, &mut c, false);
            }
        }
    });
    g.mark_changed();
}
