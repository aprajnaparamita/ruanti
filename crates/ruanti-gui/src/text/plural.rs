//! The `Plural-Forms` expression of gettext catalogues.

/// Deep enough for any real catalogue, shallow enough for any stack.
const MAX_DEPTH: u32 = 64;
/// Real expressions have a few dozen operators.
const MAX_NODES: u32 = 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Mul,
    Div,
    Mod,
    Add,
    Sub,
    Le,
    Ge,
    Lt,
    Gt,
    Eq,
    Ne,
    And,
    Or,
}

#[derive(Clone, Debug)]
enum Expr {
    N,
    Num(u64),
    Not(Box<Expr>),
    Bin(Op, Box<Expr>, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
}

impl Expr {
    fn eval(&self, n: u64) -> u64 {
        match self {
            Expr::N => n,
            Expr::Num(v) => *v,
            Expr::Not(e) => (e.eval(n) == 0).into(),
            Expr::If(c, a, b) => if c.eval(n) != 0 { a.eval(n) } else { b.eval(n) },
            Expr::Bin(op, a, b) => {
                let (a, b) = (a.eval(n), b.eval(n));
                match op {
                    Op::Mul => a.wrapping_mul(b),
                    Op::Div => a.checked_div(b).unwrap_or(0),
                    Op::Mod => a.checked_rem(b).unwrap_or(0),
                    Op::Add => a.wrapping_add(b),
                    Op::Sub => a.wrapping_sub(b),
                    Op::Le => (a <= b).into(),
                    Op::Ge => (a >= b).into(),
                    Op::Lt => (a < b).into(),
                    Op::Gt => (a > b).into(),
                    Op::Eq => (a == b).into(),
                    Op::Ne => (a != b).into(),
                    Op::And => (a != 0 && b != 0).into(),
                    Op::Or => (a != 0 || b != 0).into(),
                }
            }
        }
    }
}

/// Operators from loosest to tightest. Longer spellings come first.
const LEVELS: [&[(&str, Op)]; 6] = [
    &[("||", Op::Or)],
    &[("&&", Op::And)],
    &[("==", Op::Eq), ("!=", Op::Ne)],
    &[("<=", Op::Le), (">=", Op::Ge), ("<", Op::Lt), (">", Op::Gt)],
    &[("+", Op::Add), ("-", Op::Sub)],
    &[("*", Op::Mul), ("/", Op::Div), ("%", Op::Mod)],
];

struct Parser<'a> {
    s: &'a str,
    nodes: u32,
}

impl Parser<'_> {
    fn eat(&mut self, t: &str) -> bool {
        self.s = self.s.trim_start();
        match self.s.strip_prefix(t) {
            Some(r) => {
                self.s = r;
                true
            }
            None => false,
        }
    }

    fn ternary(&mut self, depth: u32) -> Option<Expr> {
        let depth = depth.checked_sub(1)?;
        let c = self.binary(0, depth)?;
        if !self.eat("?") {
            return Some(c);
        }
        let a = self.ternary(depth)?;
        if !self.eat(":") {
            return None;
        }
        let b = self.ternary(depth)?;
        Some(Expr::If(c.into(), a.into(), b.into()))
    }

    fn binary(&mut self, level: usize, depth: u32) -> Option<Expr> {
        let Some(ops) = LEVELS.get(level) else { return self.unary(depth) };
        let mut lhs = self.binary(level + 1, depth)?;
        while let Some(&(_, op)) = ops.iter().find(|(t, _)| self.eat(t)) {
            // Left-nested chains make the tree as deep as they are long.
            self.nodes = self.nodes.checked_sub(1)?;
            lhs = Expr::Bin(op, lhs.into(), self.binary(level + 1, depth)?.into());
        }
        Some(lhs)
    }

    fn unary(&mut self, depth: u32) -> Option<Expr> {
        let depth = depth.checked_sub(1)?;
        if self.eat("!") {
            return Some(Expr::Not(self.unary(depth)?.into()));
        }
        if self.eat("(") {
            let e = self.ternary(depth)?;
            return self.eat(")").then_some(e);
        }
        if self.eat("n") {
            return Some(Expr::N);
        }
        let end = self.s.find(|c: char| !c.is_ascii_digit()).unwrap_or(self.s.len());
        let (num, rest) = self.s.split_at(end);
        self.s = rest;
        num.parse().ok().map(Expr::Num)
    }
}

/// Picks which plural form of a translation goes with a number.
#[derive(Clone, Debug)]
pub struct PluralForm {
    count: usize,
    expr: Expr,
}

impl PluralForm {
    /// Parse `Plural-Forms: nplurals=N; plural=EXPR;`.
    pub fn parse_header(line: &str) -> Option<PluralForm> {
        let rest = line.strip_prefix("Plural-Forms: nplurals=")?.strip_suffix(';')?;
        let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let count = rest[..end].parse().ok().filter(|&c| c > 0)?;
        let expr = rest.split_once("plural=")?.1;
        let mut p = Parser { s: expr, nodes: MAX_NODES };
        let expr = p.ternary(MAX_DEPTH)?;
        p.s.trim().is_empty().then_some(PluralForm { count, expr })
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn index(&self, n: u64) -> usize {
        usize::try_from(self.expr.eval(n)).unwrap_or(usize::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(e: &str) -> Option<PluralForm> {
        PluralForm::parse_header(&format!("Plural-Forms: nplurals=3; plural={e};"))
    }

    #[test]
    fn real_languages() {
        // Polish and Arabic, as published in the gettext manual.
        let pl = form("(n==1 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2)").unwrap();
        let got: Vec<_> = [1, 2, 5, 12, 22, 25, 112].map(|n| pl.index(n)).into();
        assert_eq!(got, [0, 1, 2, 2, 1, 2, 2]);
        let ar = form("n==0 ? 0 : n==1 ? 1 : n==2 ? 2 : n%100>=3 && n%100<=10 ? 3 : n%100>=11 ? 4 : 5");
        let ar = ar.unwrap();
        let got: Vec<_> = [0, 1, 2, 5, 50, 100].map(|n| ar.index(n)).into();
        assert_eq!(got, [0, 1, 2, 3, 4, 5]);
        assert_eq!(form("n != 1").unwrap().index(7), 1);
        assert_eq!(form("!n").unwrap().index(0), 1);
        assert_eq!(form("n/0 + n%0").unwrap().index(9), 0);
    }

    #[test]
    fn rejects() {
        for e in ["", "n +", "(n", "n)", "n ? 1", "x", "n n", "1 ? 2 : "] {
            assert!(form(e).is_none(), "{e}");
        }
        assert!(PluralForm::parse_header("Plural-Forms: nplurals=0; plural=0;").is_none());
        assert!(PluralForm::parse_header("Plural-Forms: nplurals=2; plural=n").is_none());
        assert!(form(&"(".repeat(100_000)).is_none());
        assert!(form(&"!".repeat(100_000)).is_none());
        assert!(form(&format!("n{}", "+n".repeat(100_000))).is_none());
    }
}
