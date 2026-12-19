//! Molang, the game's small language of expressions: read once, worked out for each frame.
//!
//! What the game knows and a window does not (is it angry, what does it hold) is 0, and
//! [`Program::asks`] says which of it an expression needs, so it can be told and not guessed.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

/// Parentheses and calls inside each other, at most.
const DEEPEST: usize = 64;
/// Rounds of all the `loop`s of one expression, at most.
const MOST_ROUNDS: u32 = 4096;

/// An expression that was read.
#[derive(Debug, Clone, PartialEq)]
pub struct Program(Vec<Step>);

#[derive(Debug, Clone, PartialEq)]
enum Step {
    Value(Expr),
    Return(Expr),
}

#[derive(Debug, Clone, PartialEq)]
enum Expr {
    Number(f64),
    /// The value it would write over.
    This,
    /// `query.x`, its arguments ignored: none is known with them.
    Query(String),
    Variable(String),
    Set(String, Box<Expr>),
    Not(Box<Expr>),
    Minus(Box<Expr>),
    Two(Op, Box<[Expr; 2]>),
    If(Box<[Expr; 3]>),
    Call(Function, Vec<Expr>),
    Loop(Box<Expr>, Vec<Step>),
    Block(Vec<Step>),
    Break,
    Continue,
    /// Where a bone is in the model, or, when true, its angles: three numbers, for a variable.
    Bone(String, bool),
}

/// The bones of a model, by name in small letters: where each is, as an animation's `this` has it,
/// and its angles.
pub type Bones = Arc<HashMap<String, ([f64; 3], [f64; 3])>>;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Add,
    Take,
    Times,
    Over,
    Same,
    Other,
    Less,
    LessOrSame,
    More,
    MoreOrSame,
    And,
    Or,
    /// `??`: the second when the first has no value.
    Else,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Function {
    Abs,
    Acos,
    Asin,
    Atan,
    Atan2,
    Ceil,
    Clamp,
    CopySign,
    Cos,
    Roll,
    RollWhole,
    Exp,
    Floor,
    Hermite,
    InverseLerp,
    Lerp,
    LerpRotate,
    Ln,
    Max,
    Min,
    MinAngle,
    Mod,
    Pi,
    Pow,
    Random,
    RandomWhole,
    Round,
    Sign,
    Sin,
    Sqrt,
    Trunc,
}

impl Function {
    fn named(name: &str) -> Option<Function> {
        use Function::*;
        Some(match name {
            "abs" => Abs,
            "acos" => Acos,
            "asin" => Asin,
            "atan" => Atan,
            "atan2" => Atan2,
            "ceil" => Ceil,
            "clamp" => Clamp,
            "copy_sign" => CopySign,
            "cos" => Cos,
            "die_roll" => Roll,
            "die_roll_integer" => RollWhole,
            "exp" => Exp,
            "floor" => Floor,
            "hermite_blend" => Hermite,
            "inverse_lerp" => InverseLerp,
            "lerp" => Lerp,
            "lerprotate" => LerpRotate,
            "ln" => Ln,
            "max" => Max,
            "min" => Min,
            "min_angle" => MinAngle,
            "mod" => Mod,
            "pi" => Pi,
            "pow" => Pow,
            "random" => Random,
            "random_integer" => RandomWhole,
            "round" => Round,
            "sign" => Sign,
            "sin" => Sin,
            "sqrt" => Sqrt,
            "trunc" => Trunc,
            _ => return None,
        })
    }
}

/// What an expression is worked out with.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    /// Without `query.`, in small letters.
    pub queries: HashMap<String, f64>,
    /// `variable.x` and `temp.x`, the whole name, in small letters.
    pub variables: HashMap<String, f64>,
    pub this: f64,
    pub bones: Bones,
    rounds: u32,
}

enum Flow {
    Done(f64),
    Return(f64),
    Break,
    Continue,
}

impl Program {
    /// `None` when it is not Molang.
    pub fn read(text: &str) -> Option<Program> {
        let tokens = tokens(text)?;
        let mut reader = Reader {
            tokens: &tokens,
            at: 0,
            deep: 0,
        };
        let steps = reader.steps()?;
        (reader.at == tokens.len() && !steps.is_empty()).then_some(Program(steps))
    }

    pub fn number(n: f64) -> Program {
        Program(vec![Step::Value(Expr::Number(n))])
    }

    /// Its value; what is no number (a division by 0) is 0, as in the game.
    pub fn value(&self, scope: &mut Scope) -> f64 {
        scope.rounds = 0;
        let n = match run(&self.0, scope) {
            Flow::Done(n) | Flow::Return(n) => n,
            Flow::Break | Flow::Continue => 0.0,
        };
        if n.is_finite() {
            n
        } else {
            0.0
        }
    }

    /// The queries and variables it reads, as `query.x` and `variable.x`.
    pub fn asks(&self, to: &mut BTreeSet<String>) {
        walk(&self.0, &mut |e| {
            match e {
                Expr::Query(name) => to.insert(format!("query.{name}")),
                Expr::Variable(name) => to.insert(name.clone()),
                _ => false,
            };
        });
    }

    /// The variables it gives a value to.
    pub fn sets(&self, to: &mut BTreeSet<String>) {
        walk(&self.0, &mut |e| {
            if let Expr::Set(name, e) = e {
                if matches!(**e, Expr::Bone(..)) {
                    to.extend(["x", "y", "z"].map(|axis| format!("{name}.{axis}")));
                }
                to.insert(name.clone());
            }
        });
    }
}

fn walk(steps: &[Step], f: &mut dyn FnMut(&Expr)) {
    for step in steps {
        match step {
            Step::Value(e) | Step::Return(e) => walk_one(e, f),
        }
    }
}

fn walk_one(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match e {
        Expr::Set(_, e) | Expr::Not(e) | Expr::Minus(e) => walk_one(e, f),
        Expr::Two(_, both) => both.iter().for_each(|e| walk_one(e, f)),
        Expr::If(all) => all.iter().for_each(|e| walk_one(e, f)),
        Expr::Call(_, all) => all.iter().for_each(|e| walk_one(e, f)),
        Expr::Loop(count, steps) => {
            walk_one(count, f);
            walk(steps, f);
        }
        Expr::Block(steps) => walk(steps, f),
        _ => {}
    }
}

/// One step alone is its value; of several, only what is returned.
fn run(steps: &[Step], scope: &mut Scope) -> Flow {
    if let [Step::Value(e)] = steps {
        return work(e, scope);
    }
    for step in steps {
        match step {
            Step::Return(e) => {
                return match work(e, scope) {
                    Flow::Done(n) => Flow::Return(n),
                    other => other,
                }
            }
            Step::Value(e) => match work(e, scope) {
                Flow::Done(_) => {}
                other => return other,
            },
        }
    }
    Flow::Done(0.0)
}

fn work(e: &Expr, scope: &mut Scope) -> Flow {
    macro_rules! value {
        ($e:expr) => {
            match work($e, scope) {
                Flow::Done(n) => n,
                other => return other,
            }
        };
    }
    let yes = |b: bool| if b { 1.0 } else { 0.0 };
    Flow::Done(match e {
        Expr::Number(n) => *n,
        Expr::This => scope.this,
        Expr::Query(name) => scope.queries.get(name.as_str()).copied().unwrap_or(0.0),
        Expr::Variable(name) => scope.variables.get(name).copied().unwrap_or(0.0),
        Expr::Set(name, e) if matches!(**e, Expr::Bone(..)) => {
            let Expr::Bone(bone, angles) = &**e else {
                return Flow::Done(0.0);
            };
            let (at, turned) = scope.bones.get(bone).copied().unwrap_or_default();
            // `this` goes up from the ground less 24, and an origin down from there
            let three = if *angles {
                turned
            } else {
                [at[0], -at[1], at[2]]
            };
            for (axis, n) in ["x", "y", "z"].iter().zip(three) {
                scope.variables.insert(format!("{name}.{axis}"), n);
            }
            0.0
        }
        Expr::Set(name, e) => {
            let n = value!(e);
            scope.variables.insert(name.clone(), n);
            0.0
        }
        Expr::Not(e) => yes(value!(e) == 0.0),
        Expr::Minus(e) => -value!(e),
        Expr::If(all) => {
            let [if_, then, otherwise] = &**all;
            if value!(if_) != 0.0 {
                value!(then)
            } else {
                value!(otherwise)
            }
        }
        Expr::Two(op, both) => {
            let [a, b] = &**both;
            match op {
                Op::And => yes(value!(a) != 0.0 && value!(b) != 0.0),
                Op::Or => yes(value!(a) != 0.0 || value!(b) != 0.0),
                Op::Else => match a {
                    Expr::Variable(name) if !scope.variables.contains_key(name) => value!(b),
                    _ => value!(a),
                },
                _ => {
                    let (a, b) = (value!(a), value!(b));
                    match op {
                        Op::Add => a + b,
                        Op::Take => a - b,
                        Op::Times => a * b,
                        Op::Over => {
                            if b == 0.0 {
                                0.0
                            } else {
                                a / b
                            }
                        }
                        Op::Same => yes(a == b),
                        Op::Other => yes(a != b),
                        Op::Less => yes(a < b),
                        Op::LessOrSame => yes(a <= b),
                        Op::More => yes(a > b),
                        _ => yes(a >= b),
                    }
                }
            }
        }
        Expr::Call(function, all) => {
            let mut n = [0.0; 3];
            for (i, e) in all.iter().enumerate() {
                let v = value!(e);
                if let Some(place) = n.get_mut(i) {
                    *place = v;
                }
            }
            call(*function, n, scope)
        }
        Expr::Loop(count, steps) => {
            let count = value!(count).clamp(0.0, f64::from(MOST_ROUNDS)) as u32;
            for _ in 0..count {
                scope.rounds += 1;
                if scope.rounds > MOST_ROUNDS {
                    break;
                }
                match run(steps, scope) {
                    Flow::Done(_) | Flow::Continue => {}
                    Flow::Break => break,
                    Flow::Return(n) => return Flow::Return(n),
                }
            }
            0.0
        }
        Expr::Block(steps) => return run(steps, scope),
        Expr::Bone(..) => 0.0,
        Expr::Break => return Flow::Break,
        Expr::Continue => return Flow::Continue,
    })
}

/// From -180 to 180.
fn short_way(degrees: f64) -> f64 {
    (degrees + 180.0).rem_euclid(360.0) - 180.0
}

/// A number from 0 to 1 that looks like chance, the same each time it is asked at one moment: what
/// is drawn twice is drawn alike.
fn chance(scope: &Scope) -> f64 {
    let time = scope.queries.get("life_time").copied().unwrap_or(0.0);
    let n = (time * 1000.0)
        .to_bits()
        .wrapping_mul(0x9e37_79b9_7f4a_7c15);
    ((n ^ n >> 31).wrapping_mul(0xbf58_476d_1ce4_e5b9) >> 12) as f64 / (1u64 << 52) as f64
}

fn call(function: Function, [a, b, c]: [f64; 3], scope: &Scope) -> f64 {
    use Function::*;
    match function {
        Abs => a.abs(),
        Acos => a.acos().to_degrees(),
        Asin => a.asin().to_degrees(),
        Atan => a.atan().to_degrees(),
        Atan2 => a.atan2(b).to_degrees(),
        Ceil => a.ceil(),
        Clamp => a.max(b).min(c),
        CopySign => a.copysign(b),
        Cos => a.to_radians().cos(),
        // the sum of so many numbers by chance
        Roll => a.clamp(0.0, 1e6) * (b + (c - b) * chance(scope)),
        RollWhole => (a.clamp(0.0, 1e6) * (b + (c - b) * chance(scope))).round(),
        Exp => a.exp(),
        Floor => a.floor(),
        Hermite => a * a * (3.0 - 2.0 * a),
        InverseLerp => {
            if a == b {
                0.0
            } else {
                (c - a) / (b - a)
            }
        }
        Lerp => a + (b - a) * c,
        LerpRotate => a + short_way(b - a) * c,
        Ln => a.ln(),
        Max => a.max(b),
        Min => a.min(b),
        MinAngle => short_way(a),
        Mod => {
            if b == 0.0 {
                0.0
            } else {
                a % b
            }
        }
        Pi => std::f64::consts::PI,
        Pow => a.powf(b),
        Random => a + (b - a) * chance(scope),
        RandomWhole => (a + (b - a) * chance(scope)).round(),
        Round => a.round(),
        Sign => {
            if a < 0.0 {
                -1.0
            } else {
                1.0
            }
        }
        Sin => a.to_radians().sin(),
        Sqrt => a.max(0.0).sqrt(),
        Trunc => a.trunc(),
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    /// In small letters, its dots included.
    Name(String),
    Sign(&'static str),
    Text(String),
}

/// The longest first.
const SIGNS: [&str; 25] = [
    "??", "||", "&&", "==", "!=", "<=", ">=", "->", "<", ">", "=", "!", "?", ":", "+", "-", "*",
    "/", "(", ")", "{", "}", "[", "]", ";",
];

fn tokens(text: &str) -> Option<Vec<Token>> {
    let text = text.trim().to_ascii_lowercase();
    let mut rest = text.as_str();
    let mut out = Vec::new();
    loop {
        rest = rest.trim_start();
        let Some(first) = rest.chars().next() else {
            return Some(out);
        };
        let digit = |s: &str| s.starts_with(|c: char| c.is_ascii_digit());
        if digit(rest) || (first == '.' && digit(&rest[1..])) {
            let mut end = rest
                .find(|c: char| !c.is_ascii_digit() && c != '.')
                .unwrap_or(rest.len());
            if let Some(power) = rest[end..].strip_prefix('e') {
                let sign = usize::from(power.starts_with(['+', '-']));
                if digit(&power[sign..]) {
                    let digits = power[sign..].find(|c: char| !c.is_ascii_digit());
                    end += 1 + sign + digits.unwrap_or(power.len() - sign);
                }
            }
            out.push(Token::Number(rest[..end].parse().ok()?));
            rest = &rest[end..];
            rest = rest.strip_prefix('f').unwrap_or(rest);
        } else if first.is_ascii_alphabetic() || first == '_' {
            let end = rest
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.')
                .unwrap_or(rest.len());
            out.push(Token::Name(rest[..end].to_string()));
            rest = &rest[end..];
        } else if first == '\'' {
            let end = rest[1..].find('\'')?;
            out.push(Token::Text(rest[1..=end].to_string()));
            rest = &rest[end + 2..];
        } else if first == ',' {
            out.push(Token::Sign(","));
            rest = &rest[1..];
        } else {
            let sign = SIGNS.iter().find(|s| rest.starts_with(**s))?;
            out.push(Token::Sign(sign));
            rest = &rest[sign.len()..];
        }
    }
}

struct Reader<'a> {
    tokens: &'a [Token],
    at: usize,
    deep: usize,
}

impl Reader<'_> {
    fn sign(&mut self, sign: &str) -> bool {
        let there = matches!(self.tokens.get(self.at), Some(Token::Sign(s)) if *s == sign);
        self.at += usize::from(there);
        there
    }

    fn steps(&mut self) -> Option<Vec<Step>> {
        let mut out = Vec::new();
        loop {
            while self.sign(";") {}
            match self.tokens.get(self.at) {
                None | Some(Token::Sign("}")) => return Some(out),
                Some(Token::Name(n)) if n == "return" => {
                    self.at += 1;
                    out.push(Step::Return(self.whole()?));
                }
                _ => out.push(Step::Value(self.whole()?)),
            }
            if !matches!(
                self.tokens.get(self.at),
                None | Some(Token::Sign(";" | "}"))
            ) {
                return None;
            }
        }
    }

    fn whole(&mut self) -> Option<Expr> {
        self.deep += 1;
        if self.deep > DEEPEST {
            return None;
        }
        let first = self.two(0)?;
        let out = if self.sign("=") {
            let Expr::Variable(name) = first else {
                return None;
            };
            Expr::Set(name, Box::new(self.whole()?))
        } else if self.sign("?") {
            let then = self.whole()?;
            // with no `:`, 0 otherwise
            let otherwise = if self.sign(":") {
                self.whole()?
            } else {
                Expr::Number(0.0)
            };
            Expr::If(Box::new([first, then, otherwise]))
        } else {
            first
        };
        self.deep -= 1;
        Some(out)
    }

    /// Two values with a sign between, those that bind least first.
    fn two(&mut self, level: usize) -> Option<Expr> {
        const LEVELS: [&[(&str, Op)]; 7] = [
            &[("??", Op::Else)],
            &[("||", Op::Or)],
            &[("&&", Op::And)],
            &[("==", Op::Same), ("!=", Op::Other)],
            &[
                ("<=", Op::LessOrSame),
                (">=", Op::MoreOrSame),
                ("<", Op::Less),
                (">", Op::More),
            ],
            &[("+", Op::Add), ("-", Op::Take)],
            &[("*", Op::Times), ("/", Op::Over)],
        ];
        let Some(signs) = LEVELS.get(level) else {
            return self.one();
        };
        let mut out = self.two(level + 1)?;
        while let Some((_, op)) = signs.iter().find(|(s, _)| self.sign(s)) {
            let next = self.two(level + 1)?;
            out = Expr::Two(*op, Box::new([out, next]));
        }
        Some(out)
    }

    fn one(&mut self) -> Option<Expr> {
        let mut signs: Vec<&str> = Vec::new();
        loop {
            if self.sign("-") {
                // two in a row are none
                if signs.last() == Some(&"-") {
                    signs.pop();
                } else {
                    signs.push("-");
                }
            } else if self.sign("!") {
                signs.push("!");
            } else if !self.sign("+") {
                break;
            }
        }
        if signs.len() > DEEPEST {
            return None;
        }
        let mut out = Box::new(self.bare()?);
        for sign in signs.into_iter().rev() {
            out = Box::new(if sign == "-" {
                Expr::Minus(out)
            } else {
                Expr::Not(out)
            });
        }
        Some(*out)
    }

    fn bare(&mut self) -> Option<Expr> {
        let token = self.tokens.get(self.at)?.clone();
        self.at += 1;
        match token {
            Token::Number(n) => Some(Expr::Number(n)),
            // a text is only ever compared with another: a number of its own does
            Token::Text(t) => {
                let n = crate::codec::crc32(t.as_bytes());
                Some(Expr::Number(f64::from(n) + 0.5))
            }
            Token::Sign("(") => {
                let e = self.whole()?;
                self.sign(")").then_some(e)
            }
            Token::Sign("{") => self.block().map(Expr::Block),
            Token::Sign(_) => None,
            Token::Name(name) => self.named(&name),
        }
    }

    /// After its `{`.
    fn block(&mut self) -> Option<Vec<Step>> {
        self.deep += 1;
        if self.deep > DEEPEST {
            return None;
        }
        let steps = self.steps()?;
        self.deep -= 1;
        self.sign("}").then_some(steps)
    }

    fn named(&mut self, name: &str) -> Option<Expr> {
        match name {
            "this" => return Some(Expr::This),
            "true" => return Some(Expr::Number(1.0)),
            "false" => return Some(Expr::Number(0.0)),
            "break" => return Some(Expr::Break),
            "continue" => return Some(Expr::Continue),
            "loop" => {
                if !self.sign("(") {
                    return None;
                }
                let count = self.whole()?;
                if !self.sign(",") || !self.sign("{") {
                    return None;
                }
                let steps = self.block()?;
                return self.sign(")").then(|| Expr::Loop(Box::new(count), steps));
            }
            _ => {}
        }
        let angles = name.ends_with("bone_rotation");
        if angles || name.ends_with("bone_origin") {
            if let [Token::Sign("("), Token::Text(bone), Token::Sign(")"), ..] =
                &self.tokens[self.at..]
            {
                self.at += 3;
                return Some(Expr::Bone(bone.clone(), angles));
            }
        }
        let mut all = Vec::new();
        if self.sign("(") && !self.sign(")") {
            loop {
                all.push(self.whole()?);
                if self.sign(")") {
                    break;
                }
                if !self.sign(",") {
                    return None;
                }
            }
        }
        if self.sign("[") {
            self.whole()?;
            if !self.sign("]") {
                return None;
            }
        }
        // what another entity says of itself is not known here
        if self.sign("->") {
            self.bare()?;
            return Some(Expr::Number(0.0));
        }
        let (space, rest) = name.split_once('.')?;
        match space {
            "math" => Some(Expr::Call(Function::named(rest)?, all)),
            "q" | "query" => Some(Expr::Query(rest.to_string())),
            "v" | "variable" => Some(Expr::Variable(format!("variable.{rest}"))),
            "t" | "temp" => Some(Expr::Variable(format!("temp.{rest}"))),
            "c" | "context" => Some(Expr::Query(format!("context.{rest}"))),
            // what is drawn, which no number says
            "texture" | "geometry" | "material" | "array" => Some(Expr::Number(0.0)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> f64 {
        let mut scope = Scope::default();
        scope.queries.insert("life_time".into(), 2.0);
        scope.this = 5.0;
        Program::read(text).expect(text).value(&mut scope)
    }

    #[test]
    fn expressions_are_worked_out_as_the_game_does() {
        for (text, expected) in [
            ("1 + 2 * 3", 7.0),
            ("(1 + 2) * 3 - -4", 13.0),
            ("-this", -5.0),
            ("10 - 2 - 3", 5.0),
            ("Math.Cos(Query.Life_Time * 90.0f)", -1.0),
            ("math.sin(30)", 0.5),
            ("q.life_time > 1 ? 7 : 8", 7.0),
            ("0 ? 7", 0.0),
            ("1 ? 0 ? 1 : 2 : 3", 2.0),
            ("!0 && 2 == 2 || 0", 1.0),
            ("!q.life_time", 0.0),
            ("-!0 + !-1", -1.0),
            ("v.missing ?? 4", 4.0),
            ("v.a = 3; t.b = v.a * 2; return t.b + 1;", 7.0),
            ("v.a = 3;", 0.0),
            (
                "v.n = 0; loop(10, {v.n = v.n + 1; v.n > 3 ? break;}); return v.n;",
                4.0,
            ),
            ("1 / 0", 0.0),
            ("math.clamp(5, 0, 1) + math.lerp(0, 10, 0.5)", 6.0),
            ("math.mod(7, 4) + math.abs(-.5)", 3.5),
            ("math.lerprotate(350, 10, 0.5)", 360.0),
            ("'a' == 'a' && 'a' != 'b'", 1.0),
            ("q.unknown(1, 'x') + 1.5e1", 15.0),
            ("math.pi", std::f64::consts::PI),
        ] {
            assert!((of(text) - expected).abs() < 1e-9, "{text}: {}", of(text));
        }
    }

    /// The game's horse: `variable.leg_back_origin = query.bone_origin('leg1a');`
    #[test]
    fn a_variable_takes_the_place_of_a_bone() {
        let bone = ([1.0, -9.0, 3.0], [4.0, 5.0, 6.0]);
        let mut scope = Scope {
            bones: Arc::new(HashMap::from([("leg1a".to_string(), bone)])),
            ..Scope::default()
        };
        let p =
            Program::read("v.o = q.bone_origin('Leg1a'); v.r = q.bone_rotation('leg1a');").unwrap();
        p.value(&mut scope);
        let p = Program::read("v.o.y * 100 + v.r.x * 10 + v.o.z").unwrap();
        assert_eq!(p.value(&mut scope), 943.0);
    }

    #[test]
    fn what_is_not_molang_is_refused_and_nothing_hangs() {
        let deep = format!("{}1{}", "(".repeat(5000), ")".repeat(5000));
        let minus = format!("{}1", "-".repeat(100_000));
        for text in [
            "",
            "1 +",
            "(1",
            "math.nothing(1)",
            "1 2",
            "a",
            "v. = ",
            "3 = 4",
            "'x",
            "é",
            &deep,
        ] {
            assert!(Program::read(text).is_none(), "{text:.20}");
        }
        assert_eq!(of(&minus), 1.0);
        assert_eq!(of("loop(1e9, {loop(1e9, {v.x = 1;});}); return 3;"), 3.0);
    }

    #[test]
    fn it_says_what_it_needs_of_the_game() {
        let p = Program::read("v.x = q.is_angry; return v.y + Query.anim_time;").unwrap();
        let (mut asks, mut sets) = (BTreeSet::new(), BTreeSet::new());
        p.asks(&mut asks);
        p.sets(&mut sets);
        let asks: Vec<&str> = asks.iter().map(String::as_str).collect();
        assert_eq!(asks, ["query.anim_time", "query.is_angry", "variable.y"]);
        assert_eq!(sets.into_iter().collect::<Vec<_>>(), ["variable.x"]);
    }
}
