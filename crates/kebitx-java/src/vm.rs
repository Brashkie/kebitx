//! Runs a little of a mod's or the game's own code: the methods that build a model, which add boxes
//! to parts and nothing else. What a creature looks like is written nowhere but there.
//!
//! It is no Java: there are no threads, files, time or classes of the system but the few lists,
//! maps and sums such a method uses, written here. What calls anything else gets a value that is not
//! known, and what decides by one stops. Steps and calls have an end, whatever the code says.

use crate::class::{Reader, R};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Instructions run for all that is asked of one machine.
const MOST_STEPS: u64 = 60_000_000;
const DEEPEST: usize = 48;
/// Values in one list or array.
const MOST_VALUES: usize = 1 << 20;

type List = Rc<RefCell<Vec<V>>>;
type Map = Rc<RefCell<Vec<(V, V)>>>;

/// A value.
#[derive(Debug, Clone)]
pub enum V {
    Null,
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Str(Rc<str>),
    /// A class, by its name.
    Class(Rc<str>),
    Obj(Rc<Obj>),
    /// A list, a set or an array.
    List(List),
    Map(Map),
    Entry(Rc<(V, V)>),
    /// What is gone through, and where one is in it.
    Iter(Rc<RefCell<(Vec<V>, usize)>>),
    Lambda(Rc<Lambda>),
    /// What comes from something that is not run here.
    Unknown,
}

#[derive(Debug)]
pub struct Obj {
    pub class: Rc<str>,
    pub fields: RefCell<HashMap<Rc<str>, V>>,
}

/// A method to be called later, with what it was given already.
#[derive(Debug)]
pub struct Lambda {
    kind: u8,
    target: Target,
    given: Vec<V>,
}

#[derive(Debug, Clone)]
struct Target {
    class: Rc<str>,
    name: Rc<str>,
    kind: Rc<str>,
}

/// Gives a value of an enum its name and its place. No field of the game's is called so.
fn call_it(one: &V, name: V, place: V) {
    if let V::Obj(o) = one {
        let mut fields = o.fields.borrow_mut();
        fields.insert("$name".into(), name);
        fields.insert("$ordinal".into(), place);
    }
}

fn object(class: Rc<str>, fields: HashMap<Rc<str>, V>) -> V {
    let fields = RefCell::new(fields);
    V::Obj(Rc::new(Obj { class, fields }))
}

impl V {
    pub fn list(all: Vec<V>) -> V {
        V::List(Rc::new(RefCell::new(all)))
    }
    pub fn map(all: Vec<(V, V)>) -> V {
        V::Map(Rc::new(RefCell::new(all)))
    }
    /// The field of an object.
    pub fn field(&self, name: &str) -> Option<V> {
        match self {
            V::Obj(o) => o.fields.borrow().get(name).cloned(),
            _ => None,
        }
    }
    /// Writes a field of an object, if it has it.
    pub fn write(&self, name: &str, v: V) {
        if let V::Obj(o) = self {
            if let Some(there) = o.fields.borrow_mut().get_mut(name) {
                *there = v;
            }
        }
    }
    pub fn number(&self) -> Option<f64> {
        Some(match self {
            V::Int(n) => f64::from(*n),
            V::Long(n) => *n as f64,
            V::Float(n) => f64::from(*n),
            V::Double(n) => *n,
            _ => return None,
        })
    }
    pub fn text(&self) -> Option<Rc<str>> {
        match self {
            V::Str(s) => Some(s.clone()),
            _ => None,
        }
    }
    /// The same thing, or the same text or number.
    pub fn same(&self, other: &V) -> bool {
        match (self, other) {
            (V::Null, V::Null) => true,
            (V::Str(a), V::Str(b)) | (V::Class(a), V::Class(b)) => a == b,
            (V::Obj(a), V::Obj(b)) => Rc::ptr_eq(a, b),
            (V::List(a), V::List(b)) => Rc::ptr_eq(a, b),
            (V::Map(a), V::Map(b)) => Rc::ptr_eq(a, b),
            (V::Lambda(a), V::Lambda(b)) => Rc::ptr_eq(a, b),
            _ => match (self.number(), other.number()) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            },
        }
    }
    /// All there is in a list, or the entries of a map.
    pub fn each(&self) -> Vec<V> {
        match self {
            V::List(all) => all.borrow().clone(),
            V::Map(all) => {
                let all = all.borrow();
                all.iter().map(|e| V::Entry(Rc::new(e.clone()))).collect()
            }
            _ => Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
enum Const {
    Text(Rc<str>),
    Class(u16),
    Str(u16),
    Int(i32),
    Float(f32),
    Long(i64),
    Double(f64),
    Pair(u16, u16),
    Handle(u8, u16),
    /// A bootstrap method's number, and a name and type.
    Dynamic(u16, u16),
    Other,
}

struct Method {
    name: Rc<str>,
    kind: Rc<str>,
    access: u16,
    code: Vec<u8>,
    locals: usize,
}

struct Field {
    name: Rc<str>,
    kind: Rc<str>,
    access: u16,
}

impl Field {
    /// What it has before anything is written to it.
    fn unset(&self) -> V {
        match self.kind.as_bytes().first() {
            Some(b'L' | b'[') => V::Null,
            Some(b'J') => V::Long(0),
            Some(b'F') => V::Float(0.0),
            Some(b'D') => V::Double(0.0),
            _ => V::Int(0),
        }
    }
}

/// A class, with its code.
struct Loaded {
    name: Rc<str>,
    above: Option<Rc<str>>,
    interfaces: Vec<Rc<str>>,
    access: u16,
    pool: Vec<Const>,
    fields: Vec<Field>,
    methods: Vec<Rc<Method>>,
    bootstraps: Vec<(u16, Vec<u16>)>,
}

const STATIC: u16 = 0x0008;
const ENUM: u16 = 0x4000;

impl Loaded {
    fn constant_at(&self, i: u16) -> R<&Const> {
        let found = self.pool.get(usize::from(i));
        found.ok_or_else(|| "no such constant".to_string())
    }
    fn text(&self, i: u16) -> R<Rc<str>> {
        match self.constant_at(i)? {
            Const::Text(s) => Ok(s.clone()),
            _ => Err("not a text".into()),
        }
    }
    fn class(&self, i: u16) -> R<Rc<str>> {
        match self.constant_at(i)? {
            Const::Class(n) => self.text(*n),
            _ => Err("not a class".into()),
        }
    }
    fn pair(&self, i: u16) -> R<(Rc<str>, Rc<str>)> {
        match self.constant_at(i)? {
            Const::Pair(a, b) => Ok((self.text(*a)?, self.text(*b)?)),
            _ => Err("not a name and type".into()),
        }
    }
    fn target(&self, i: u16) -> R<Target> {
        let Const::Pair(class, pair) = self.constant_at(i)? else {
            return Err("not a member".into());
        };
        let (name, kind) = self.pair(*pair)?;
        let class = self.class(*class)?;
        Ok(Target { class, name, kind })
    }
    fn constant(&self, i: u16) -> R<V> {
        Ok(match self.constant_at(i)? {
            Const::Int(n) => V::Int(*n),
            Const::Float(n) => V::Float(*n),
            Const::Long(n) => V::Long(*n),
            Const::Double(n) => V::Double(*n),
            Const::Str(n) => V::Str(self.text(*n)?),
            Const::Class(n) => V::Class(self.text(*n)?),
            _ => V::Unknown,
        })
    }

    fn read(bytes: &[u8]) -> R<Loaded> {
        let mut r = Reader { b: bytes, at: 0 };
        if r.u32()? != 0xCAFE_BABE {
            return Err("not a class file".into());
        }
        r.u32()?;
        let pool = constants(&mut r)?;
        let mut c = Loaded {
            name: "".into(),
            above: None,
            interfaces: Vec::new(),
            access: r.u16()?,
            pool,
            fields: Vec::new(),
            methods: Vec::new(),
            bootstraps: Vec::new(),
        };
        c.name = c.class(r.u16()?)?;
        let above = r.u16()?;
        if above != 0 {
            c.above = Some(c.class(above)?);
        }
        for _ in 0..r.u16()? {
            c.interfaces.push(c.class(r.u16()?)?);
        }
        for _ in 0..r.u16()? {
            let access = r.u16()?;
            let (name, kind) = (c.text(r.u16()?)?, c.text(r.u16()?)?);
            c.attributes(&mut r)?;
            c.fields.push(Field { name, kind, access });
        }
        for _ in 0..r.u16()? {
            let access = r.u16()?;
            let (name, kind) = (c.text(r.u16()?)?, c.text(r.u16()?)?);
            let (mut code, mut locals) = (Vec::new(), 0);
            for (what, body) in c.attributes(&mut r)? {
                if &*what == "Code" {
                    let mut b = Reader { b: body, at: 0 };
                    b.u16()?;
                    locals = usize::from(b.u16()?);
                    let n = b.u32()? as usize;
                    code = b.bytes(n)?.to_vec();
                }
            }
            c.methods.push(Rc::new(Method {
                name,
                kind,
                access,
                code,
                locals,
            }));
        }
        for (what, body) in c.attributes(&mut r)? {
            if &*what != "BootstrapMethods" {
                continue;
            }
            let mut b = Reader { b: body, at: 0 };
            for _ in 0..b.u16()? {
                let handle = b.u16()?;
                let mut given = Vec::new();
                for _ in 0..b.u16()? {
                    given.push(b.u16()?);
                }
                c.bootstraps.push((handle, given));
            }
        }
        Ok(c)
    }

    fn attributes<'b>(&self, r: &mut Reader<'b>) -> R<Vec<(Rc<str>, &'b [u8])>> {
        let mut out = Vec::new();
        for _ in 0..r.u16()? {
            let what = self.text(r.u16()?)?;
            let n = r.u32()? as usize;
            out.push((what, r.bytes(n)?));
        }
        Ok(out)
    }

    fn method(&self, name: &str, kind: &str) -> Option<Rc<Method>> {
        let same = |m: &&Rc<Method>| &*m.name == name && &*m.kind == kind;
        self.methods.iter().find(same).cloned()
    }
}

fn constants(r: &mut Reader) -> R<Vec<Const>> {
    let count = usize::from(r.u16()?);
    let mut pool = vec![Const::Other];
    while pool.len() < count {
        let one = match r.u8()? {
            1 => {
                let n = usize::from(r.u16()?);
                Const::Text(String::from_utf8_lossy(r.bytes(n)?).into())
            }
            3 => Const::Int(r.u32()? as i32),
            4 => Const::Float(f32::from_bits(r.u32()?)),
            tag @ (5 | 6) => {
                let bits = (u64::from(r.u32()?) << 32) | u64::from(r.u32()?);
                pool.push(if tag == 5 {
                    Const::Long(bits as i64)
                } else {
                    Const::Double(f64::from_bits(bits))
                });
                Const::Other
            }
            7 => Const::Class(r.u16()?),
            8 => Const::Str(r.u16()?),
            9..=12 => Const::Pair(r.u16()?, r.u16()?),
            15 => Const::Handle(r.u8()?, r.u16()?),
            17 | 18 => Const::Dynamic(r.u16()?, r.u16()?),
            16 | 19 | 20 => {
                r.u16()?;
                Const::Other
            }
            t => return Err(format!("unknown constant tag {t}")),
        };
        pool.push(one);
    }
    Ok(pool)
}

/// How many values a method takes, by its descriptor, and whether it gives one.
fn shape(kind: &str) -> R<(usize, bool)> {
    let parts = kind.strip_prefix('(').and_then(|k| k.split_once(')'));
    let (takes, gives) = parts.ok_or("not a method")?;
    let (mut count, mut rest) = (0, takes.as_bytes());
    while let Some(first) = rest.first() {
        match first {
            b'[' => {
                rest = &rest[1..];
                continue;
            }
            b'L' => {
                let end = rest.iter().position(|b| *b == b';');
                rest = &rest[end.ok_or("not a method")? + 1..];
            }
            _ => rest = &rest[1..],
        }
        count += 1;
    }
    Ok((count, gives != "V"))
}

/// What the code is run with.
pub struct Machine<'a> {
    read: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    classes: HashMap<Rc<str>, Option<Rc<Loaded>>>,
    statics: HashMap<(Rc<str>, Rc<str>), V>,
    started: HashSet<Rc<str>>,
    steps: u64,
    /// In a method of this name, a call that fails gives what is not known, and it goes on.
    forgives: Option<Rc<str>>,
}

/// Which method a call is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    /// The class's, of no object.
    OfClass,
    /// The object's own.
    OfObject,
    /// That very one, whatever the object is.
    Exact,
}

const UNDECIDED: &str = "it depends on what is not known";

impl<'a> Machine<'a> {
    /// `read` gives a class file, by its path: `net/minecraft/X.class`.
    pub fn new(read: &'a dyn Fn(&str) -> Option<Vec<u8>>) -> Machine<'a> {
        Machine {
            read,
            classes: HashMap::new(),
            statics: HashMap::new(),
            started: HashSet::new(),
            steps: 0,
            forgives: None,
        }
    }

    /// Calls a method of a class that takes nothing.
    pub fn call(&mut self, class: &str, name: &str, kind: &str) -> R<V> {
        let target = Target {
            class: class.into(),
            name: name.into(),
            kind: kind.into(),
        };
        self.invoke(&target, Vec::new(), How::OfClass, 0)
    }

    /// The same for one that does many things, each by itself: what fails is left out.
    pub fn call_each(&mut self, class: &str, name: &str, kind: &str) -> R<V> {
        self.forgives = Some(name.into());
        let out = self.call(class, name, kind);
        self.forgives = None;
        out
    }

    /// Every static field of a class and what it has.
    pub fn fixed(&mut self, class: &str) -> Vec<(Rc<str>, V)> {
        let class: Rc<str> = class.into();
        self.start(&class, 0);
        let mine = self.statics.iter().filter(|((c, _), _)| *c == class);
        mine.map(|((_, f), v)| (f.clone(), v.clone())).collect()
    }

    fn load(&mut self, name: &Rc<str>) -> Option<Rc<Loaded>> {
        if let Some(there) = self.classes.get(name) {
            return there.clone();
        }
        let found = (self.read)(&format!("{name}.class"))
            .and_then(|b| Loaded::read(&b).ok())
            .map(Rc::new);
        self.classes.insert(name.clone(), found.clone());
        found
    }

    /// Runs what a class does before it is first used. What fails in it leaves the rest unset.
    fn start(&mut self, name: &Rc<str>, deep: usize) {
        if !self.started.insert(name.clone()) {
            return;
        }
        let Some(class) = self.load(name) else { return };
        for f in class.fields.iter().filter(|f| f.access & STATIC != 0) {
            self.statics
                .insert((name.clone(), f.name.clone()), f.unset());
        }
        if let Some(m) = class.method("<clinit>", "()V") {
            let _ = self.run(&class, &m, Vec::new(), deep + 1);
        }
        // the values of an enum are what tells them apart, whatever of them could not be made
        let values = class.fields.iter().filter(|f| f.access & ENUM != 0);
        for (i, f) in values.enumerate() {
            let key = (name.clone(), f.name.clone());
            if !matches!(self.statics.get(&key), Some(V::Obj(_))) {
                let one = object(name.clone(), HashMap::new());
                call_it(&one, V::Str(f.name.clone()), V::Int(i as i32));
                self.statics.insert(key, one);
            }
        }
    }

    /// The values of an enum, in order.
    fn values(&mut self, class: &Rc<str>) -> Option<Vec<V>> {
        let loaded = self.load(class).filter(|c| c.access & ENUM != 0)?;
        self.start(class, 0);
        let names = loaded.fields.iter().filter(|f| f.access & ENUM != 0);
        let value = |f: &Field| self.statics.get(&(class.clone(), f.name.clone()));
        names.map(|f| value(f).cloned()).collect()
    }

    /// Is a class another, or does it come from it?
    pub fn is_one(&mut self, class: &str, of: &str) -> bool {
        let mut all: Vec<Rc<str>> = vec![class.into()];
        let mut i = 0;
        while i < all.len().min(64) {
            if *all[i] == *of {
                return true;
            }
            if let Some(c) = self.load(&all[i].clone()) {
                all.extend(c.interfaces.iter().chain(&c.above).cloned());
            }
            i += 1;
        }
        false
    }

    /// Makes an object, with the constructor of that descriptor.
    pub fn build(&mut self, class: &str, kind: &str, given: Vec<V>) -> R<V> {
        let class: Rc<str> = class.into();
        self.start(&class, 0);
        let one = self.make(&class);
        self.on(&one, &class, "<init>", kind, given)?;
        Ok(one)
    }

    /// Calls a method on an object: that of `class` for a constructor, else its own.
    pub fn on(&mut self, one: &V, class: &str, name: &str, kind: &str, mut given: Vec<V>) -> R<V> {
        let target = Target {
            class: class.into(),
            name: name.into(),
            kind: kind.into(),
        };
        let how = if name == "<init>" {
            How::Exact
        } else {
            How::OfObject
        };
        given.insert(0, one.clone());
        self.invoke(&target, given, how, 0)
    }

    /// The method a call reaches: of its class, of one above, or of an interface of theirs.
    fn find(&mut self, class: &Rc<str>, t: &Target) -> Option<(Rc<Loaded>, Rc<Method>)> {
        let mut others = vec![class.clone()];
        let mut at = Some(class.clone());
        for _ in 0..DEEPEST {
            let Some(c) = at.take().and_then(|n| self.load(&n)) else {
                break;
            };
            if let Some(m) = c.method(&t.name, &t.kind) {
                return Some((c.clone(), m));
            }
            others.extend(c.interfaces.iter().cloned());
            at.clone_from(&c.above);
        }
        let mut i = 0;
        while i < others.len().min(64) {
            if let Some(c) = self.load(&others[i].clone()) {
                if let Some(m) = c.method(&t.name, &t.kind) {
                    return Some((c.clone(), m));
                }
                others.extend(c.interfaces.iter().cloned());
            }
            i += 1;
        }
        None
    }

    fn invoke(&mut self, t: &Target, given: Vec<V>, how: How, deep: usize) -> R<V> {
        if deep > DEEPEST {
            return Err("calls nested too deep".into());
        }
        if let (Some(V::Lambda(l)), true) = (given.first(), how != How::OfClass) {
            let l = l.clone();
            let mut all = l.given.clone();
            all.extend(given.into_iter().skip(1));
            if l.kind == 8 {
                // a constructor: what it makes comes first
                let made = self.make(&l.target.class);
                all.insert(0, made.clone());
                self.invoke(&l.target, all, How::Exact, deep + 1)?;
                return Ok(made);
            }
            let how = match l.kind {
                6 => How::OfClass,
                7 => How::Exact,
                _ => How::OfObject,
            };
            return self.invoke(&l.target, all, how, deep + 1);
        }
        if let Some(out) = self.system(t, &given, deep)? {
            return Ok(out);
        }
        let own = match given.first() {
            Some(V::Obj(o)) if how == How::OfObject => o.class.clone(),
            _ => t.class.clone(),
        };
        let found = self.find(&own, t).or_else(|| self.find(&t.class, t));
        match found {
            Some((class, m)) if !m.code.is_empty() => {
                if m.access & STATIC != 0 {
                    self.start(&class.name, deep);
                }
                self.run(&class, &m, given, deep + 1)
            }
            _ => Ok(V::Unknown),
        }
    }

    /// A new object of a class, or the list or map it is.
    fn make(&mut self, class: &Rc<str>) -> V {
        match class.rsplit('/').next().unwrap_or_default() {
            "ArrayList" | "LinkedList" | "HashSet" | "LinkedHashSet" => V::list(Vec::new()),
            "HashMap" | "LinkedHashMap" | "EnumMap" | "TreeMap" | "Object2ObjectArrayMap" => {
                V::map(Vec::new())
            }
            _ => {
                let mut fields = HashMap::new();
                let mut at = Some(class.clone());
                for _ in 0..DEEPEST {
                    let Some(c) = at.take().and_then(|n| self.load(&n)) else {
                        break;
                    };
                    for f in c.fields.iter().filter(|f| f.access & STATIC == 0) {
                        fields.entry(f.name.clone()).or_insert_with(|| f.unset());
                    }
                    at.clone_from(&c.above);
                }
                object(class.clone(), fields)
            }
        }
    }

    /// What is not the game's code: `None` when it is not one of those written here.
    fn system(&mut self, t: &Target, given: &[V], deep: usize) -> R<Option<V>> {
        let (class, name) = (&*t.class, &*t.name);
        if let Some(v) = self.of_the_game(t, given) {
            return Ok(Some(v));
        }
        if class.starts_with("org/joml/Vector") {
            if let Some(v) = vector(name, given) {
                return Ok(Some(v));
            }
        }
        if name == "<init>" && class.starts_with("java/lang/") {
            if let ("java/lang/Enum", [one, called, place]) = (class, given) {
                call_it(one, called.clone(), place.clone());
            }
            return Ok(Some(V::Null));
        }
        let first = given.first();
        if let (Some(V::Obj(o)), "ordinal" | "name", 1) = (first, name, given.len()) {
            if let Some(v) = o.fields.borrow().get(format!("${name}").as_str()) {
                return Ok(Some(v.clone()));
            }
        }
        let systems = ["java/", "com/google/common/", "it/unimi/"];
        if !systems.iter().any(|s| class.starts_with(s)) {
            // an enum's own list
            let all = name == "values" && given.is_empty();
            return Ok(all.then(|| self.values(&t.class)).flatten().map(V::list));
        }
        let inner = match (first, name) {
            (Some(V::Str(s)), _) if class.starts_with("java/lang/") && name != "valueOf" => {
                Some(of_text(s, name, given))
            }
            (Some(V::Entry(e)), "getKey") => Some(e.0.clone()),
            (Some(V::Entry(e)), "getValue") => Some(e.1.clone()),
            (Some(V::Iter(it)), "hasNext") => {
                let it = it.borrow();
                Some(V::Int(i32::from(it.1 < it.0.len())))
            }
            (Some(V::Iter(it)), "next") => {
                let mut it = it.borrow_mut();
                it.1 += 1;
                Some(it.0.get(it.1 - 1).cloned().ok_or("no more")?)
            }
            (Some(V::List(all)), _) => self.list(all, name, given, deep)?,
            (Some(V::Map(all)), _) => self.map(all, name, given, deep)?,
            _ => None,
        };
        if inner.is_some() {
            return Ok(inner);
        }
        if let ("java/util/Arrays", "setAll", [V::List(all), each]) = (class, name, given) {
            let count = all.borrow().len();
            for i in 0..count {
                let one = vec![each.clone(), V::Int(i as i32)];
                let made = self.invoke(&call_of("apply"), one, How::OfObject, deep + 1)?;
                all.borrow_mut()[i] = made;
            }
            return Ok(Some(V::Null));
        }
        let first = given.first().cloned().unwrap_or(V::Unknown);
        let short = class.rsplit('/').next().unwrap_or_default();
        Ok(Some(match (short, name) {
            ("Math" | "StrictMath", _) => math(name, given),
            ("Float" | "Integer" | "Double" | "Boolean" | "Long" | "Number", _) => {
                let itself = name == "valueOf" || name.ends_with("Value");
                if itself {
                    first
                } else {
                    V::Unknown
                }
            }
            ("String", "valueOf") if &*t.kind == "(I)Ljava/lang/String;" => match first {
                V::Int(n) => V::Str(n.to_string().into()),
                _ => V::Unknown,
            },
            ("Objects", "requireNonNull" | "requireNonNullElse") => first,
            (
                "List" | "Set" | "Arrays" | "ImmutableList" | "ImmutableSet" | "Lists" | "Sets",
                "of" | "copyOf" | "asList" | "newArrayList" | "newHashSet" | "newLinkedHashSet",
            ) => V::list(match given {
                // the last may be an array of the rest
                [V::List(all)] => all.borrow().clone(),
                _ => given.to_vec(),
            }),
            ("EnumSet", "allOf") => match &first {
                V::Class(c) => self.values(c).map_or(V::Unknown, V::list),
                _ => V::Unknown,
            },
            ("EnumSet", "of") => V::list(given.to_vec()),
            ("EnumSet", "noneOf") | ("Collections", "emptyList" | "emptySet") => {
                V::list(Vec::new())
            }
            ("Map", "of") => {
                let pairs = given.as_chunks::<2>().0.iter();
                V::map(pairs.map(|[k, v]| (k.clone(), v.clone())).collect())
            }
            ("Map" | "ImmutableMap", "copyOf") | ("Maps", "newEnumMap" | "immutableEnumMap") => {
                match first {
                    V::Map(m) => V::map(m.borrow().clone()),
                    _ => V::Unknown,
                }
            }
            ("ImmutableMap", "builder" | "of")
            | ("Maps", "newHashMap" | "newLinkedHashMap")
            | ("Collections", "emptyMap") => V::map(Vec::new()),
            _ => return Ok(None),
        }))
    }

    /// A few of the game's own that its code does in a longer way.
    fn of_the_game(&mut self, t: &Target, given: &[V]) -> Option<V> {
        let name = &*t.name;
        let number = |i: usize| given.get(i).and_then(V::number);
        match &*t.class {
            "net/minecraft/util/Mth" => match (name, number(0)) {
                ("sin", Some(n)) => Some(V::Float(n.sin() as f32)),
                ("cos", Some(n)) => Some(V::Float(n.cos() as f32)),
                _ => None,
            },
            "net/minecraft/util/Util" if name == "allOfEnumExcept" => {
                let Some(V::Obj(one)) = given.first() else {
                    return Some(V::Unknown);
                };
                let all = self.values(&one.class).unwrap_or_default();
                let rest = all.into_iter().filter(|v| !v.same(&given[0]));
                Some(V::list(rest.collect()))
            }
            "net/minecraft/resources/Identifier" | "net/minecraft/resources/ResourceLocation" => {
                let text = |i: usize| given.get(i).and_then(V::text);
                let (space, path): (Rc<str>, Rc<str>) = match (name, text(0)?, text(1)) {
                    ("withDefaultNamespace", path, _) => ("minecraft".into(), path),
                    ("fromNamespaceAndPath" | "tryBuild", space, Some(path)) => (space, path),
                    ("parse" | "tryParse", all, _) => match all.split_once(':') {
                        Some((space, path)) => (space.into(), path.into()),
                        None => ("minecraft".into(), all),
                    },
                    _ => return None,
                };
                let fields = HashMap::from([
                    ("namespace".into(), V::Str(space)),
                    ("path".into(), V::Str(path)),
                ]);
                Some(object(t.class.clone(), fields))
            }
            _ => None,
        }
    }

    fn list(&mut self, all: &List, name: &str, given: &[V], deep: usize) -> R<Option<V>> {
        let yes = |b: bool| V::Int(i32::from(b));
        Ok(Some(match (name, given) {
            ("<init>", _) => {
                let more = given.get(1).map(V::each).unwrap_or_default();
                all.borrow_mut().extend(more);
                V::Null
            }
            ("size", _) => V::Int(all.borrow().len() as i32),
            ("isEmpty", _) => yes(all.borrow().is_empty()),
            ("get", [_, i]) => {
                let i = i.number().ok_or(UNDECIDED)? as usize;
                all.borrow().get(i).cloned().ok_or("out of the list")?
            }
            ("add", [_, v]) => {
                if all.borrow().len() >= MOST_VALUES {
                    return Err("a list too long".into());
                }
                all.borrow_mut().push(v.clone());
                yes(true)
            }
            ("addAll", [_, more]) => {
                let more = more.each();
                all.borrow_mut().extend(more);
                yes(true)
            }
            ("contains", [_, v]) => {
                if matches!(v, V::Unknown) {
                    return Err(UNDECIDED.into());
                }
                yes(all.borrow().iter().any(|one| one.same(v)))
            }
            ("remove", [_, v]) => {
                let before = all.borrow().len();
                all.borrow_mut().retain(|one| !one.same(v));
                yes(all.borrow().len() < before)
            }
            ("iterator", _) => V::Iter(Rc::new(RefCell::new((all.borrow().clone(), 0)))),
            ("stream" | "toList" | "clone", _) => V::list(all.borrow().clone()),
            ("forEach" | "map" | "filter", [_, each]) => {
                let values = all.borrow().clone();
                let mut out = Vec::new();
                for v in values {
                    let got = vec![each.clone(), v.clone()];
                    match (
                        name,
                        self.invoke(&call_of(name), got, How::OfObject, deep + 1)?,
                    ) {
                        ("filter", V::Int(0)) => {}
                        ("filter", V::Int(_)) => out.push(v),
                        ("filter", _) => return Err(UNDECIDED.into()),
                        (_, got) => out.push(got),
                    }
                }
                V::list(out)
            }
            _ => return Ok(None),
        }))
    }

    fn map(&mut self, all: &Map, name: &str, given: &[V], deep: usize) -> R<Option<V>> {
        let yes = |b: bool| V::Int(i32::from(b));
        let place = |key: &V| all.borrow().iter().position(|(k, _)| k.same(key));
        let found = |key: &V| place(key).map(|i| all.borrow()[i].1.clone());
        let put = |key: &V, v: &V| match place(key) {
            Some(i) => std::mem::replace(&mut all.borrow_mut()[i].1, v.clone()),
            None => {
                all.borrow_mut().push((key.clone(), v.clone()));
                V::Null
            }
        };
        let itself = V::Map(all.clone());
        Ok(Some(match (name, given) {
            ("<init>", _) => {
                if let Some(V::Map(more)) = given.get(1) {
                    let more = more.borrow().clone();
                    all.borrow_mut().extend(more);
                }
                V::Null
            }
            ("put", [_, k, v]) => {
                if all.borrow().len() >= MOST_VALUES {
                    return Err("a map too long".into());
                }
                put(k, v)
            }
            ("putIfAbsent", [_, k, v]) => found(k).unwrap_or_else(|| put(k, v)),
            ("putAll", [_, V::Map(more)]) => {
                let more = more.borrow().clone();
                for (k, v) in &more {
                    put(k, v);
                }
                itself
            }
            ("build" | "buildOrThrow" | "buildKeepingLast", _) => itself,
            ("get", [_, k]) => found(k).unwrap_or(V::Null),
            ("getOrDefault", [_, k, other]) => found(k).unwrap_or(other.clone()),
            ("containsKey", [_, k]) => yes(place(k).is_some()),
            ("remove", [_, k]) => place(k).map_or(V::Null, |i| all.borrow_mut().remove(i).1),
            ("size", _) => V::Int(all.borrow().len() as i32),
            ("isEmpty", _) => yes(all.borrow().is_empty()),
            ("entrySet", _) => V::list(itself.each()),
            ("keySet", _) => V::list(all.borrow().iter().map(|e| e.0.clone()).collect()),
            ("values", _) => V::list(all.borrow().iter().map(|e| e.1.clone()).collect()),
            ("computeIfAbsent", [_, k, make]) => match found(k) {
                Some(v) => v,
                None => {
                    let given = vec![make.clone(), k.clone()];
                    let v = self.invoke(&call_of("apply"), given, How::OfObject, deep + 1)?;
                    put(k, &v);
                    v
                }
            },
            ("forEach", [_, each]) => {
                let pairs = all.borrow().clone();
                for (k, v) in pairs {
                    let given = vec![each.clone(), k, v];
                    self.invoke(&call_of("accept"), given, How::OfObject, deep + 1)?;
                }
                V::Null
            }
            _ => return Ok(None),
        }))
    }

    /// `invokedynamic`: a method to be called later, or texts put together.
    fn dynamic(&mut self, class: &Loaded, i: u16, stack: &mut Vec<V>) -> R<V> {
        let Const::Dynamic(boot, pair) = class.constant_at(i)? else {
            return Err("not a dynamic call".into());
        };
        let (_, kind) = class.pair(*pair)?;
        let given = taken(stack, shape(&kind)?.0)?;
        let boot = class.bootstraps.get(usize::from(*boot));
        let (handle, args) = boot.ok_or("no such method")?;
        let Const::Handle(_, how) = class.constant_at(*handle)? else {
            return Err("not a method".into());
        };
        match &*class.target(*how)?.name {
            "metafactory" | "altMetafactory" => {
                let to = class.constant_at(*args.get(1).ok_or("not a lambda")?)?;
                let Const::Handle(kind, to) = to else {
                    return Err("not a lambda".into());
                };
                let target = class.target(*to)?;
                let kind = *kind;
                Ok(V::Lambda(Rc::new(Lambda {
                    kind,
                    target,
                    given,
                })))
            }
            "makeConcatWithConstants" => {
                let recipe = class.constant(*args.first().ok_or("no recipe")?)?;
                let recipe = recipe.text().ok_or("no recipe")?;
                let (mut given, mut fixed) = (given.into_iter(), args.iter().skip(1));
                let mut out = String::new();
                for c in recipe.chars() {
                    let part = match c {
                        '\u{1}' => given.next().ok_or("too few texts")?,
                        '\u{2}' => class.constant(*fixed.next().ok_or("too few texts")?)?,
                        c => {
                            out.push(c);
                            continue;
                        }
                    };
                    match part {
                        V::Str(s) => out.push_str(&s),
                        V::Int(n) => out.push_str(&n.to_string()),
                        V::Long(n) => out.push_str(&n.to_string()),
                        _ => return Ok(V::Unknown),
                    }
                }
                Ok(V::Str(out.into()))
            }
            _ => Ok(V::Unknown),
        }
    }

    /// A static field, as it is read or written: of its class, or of one above.
    fn static_key(&mut self, t: &Target, deep: usize) -> (Rc<str>, Rc<str>) {
        let mut own = t.class.clone();
        for _ in 0..DEEPEST {
            self.start(&own, deep);
            let key = (own.clone(), t.name.clone());
            if self.statics.contains_key(&key) {
                return key;
            }
            let Some(next) = self.load(&own).and_then(|c| c.above.clone()) else {
                break;
            };
            own = next;
        }
        (t.class.clone(), t.name.clone())
    }

    /// A call: what it gives, if it gives something.
    fn calls(&mut self, op: u8, t: &Target, s: &mut Vec<V>, forgives: bool, deep: usize) -> R<()> {
        const OF_A_CLASS: u8 = 184;
        let (count, gives) = shape(&t.kind)?;
        let on_one = op != OF_A_CLASS;
        let given = taken(s, count + usize::from(on_one))?;
        if on_one && matches!(given[0], V::Null) {
            return Err("nothing there".into());
        }
        let out = if on_one && matches!(given[0], V::Unknown) {
            // what is called of what is not known gives what is not known
            V::Unknown
        } else {
            // a builder's `put` gives the builder
            let builder = on_one && t.class.ends_with("$Builder") && t.name.starts_with("put");
            let itself = builder.then(|| given[0].clone());
            let how = match op {
                OF_A_CLASS => How::OfClass,
                183 => How::Exact,
                _ => How::OfObject,
            };
            match self.invoke(t, given, how, deep) {
                Ok(v) => itself.unwrap_or(v),
                Err(_) if forgives && self.steps < MOST_STEPS => itself.unwrap_or(V::Unknown),
                Err(e) => return Err(e),
            }
        };
        if gives {
            s.push(out);
        }
        Ok(())
    }

    fn run(&mut self, class: &Rc<Loaded>, m: &Rc<Method>, given: Vec<V>, deep: usize) -> R<V> {
        if deep > DEEPEST {
            return Err("calls nested too deep".into());
        }
        let forgives = self.forgives.as_deref() == Some(&*m.name);
        let mut locals = Vec::with_capacity(m.locals.max(given.len()));
        for v in given {
            let two = wide(&v);
            locals.push(v);
            if two {
                locals.push(V::Null);
            }
        }
        locals.resize(m.locals.max(locals.len()), V::Null);
        let mut s: Vec<V> = Vec::new();
        let code = &m.code;
        let mut at = 0usize;
        macro_rules! pop {
            () => {
                s.pop().ok_or("an empty stack")?
            };
        }
        macro_rules! local {
            ($i:expr) => {
                locals.get_mut(usize::from($i)).ok_or("no such local")?
            };
        }
        loop {
            self.steps += 1;
            if self.steps > MOST_STEPS {
                return Err("too many steps".into());
            }
            if s.len() > 4096 {
                return Err("a stack too long".into());
            }
            let from = at;
            let byte = |i: usize| code.get(from + i).copied().ok_or("out of the code");
            let short = |i: usize| -> R<u16> { Ok(u16::from_be_bytes([byte(i)?, byte(i + 1)?])) };
            let int = |i: usize| -> R<i32> {
                Ok((i32::from(short(i)?) << 16) | i32::from(short(i + 2)?))
            };
            let jump = |by: i32| {
                usize::try_from(from as i64 + i64::from(by)).map_err(|_| "out of the code")
            };
            let op = byte(0)?;
            at += 1;
            match op {
                0 => {}
                1 => s.push(V::Null),
                2..=8 => s.push(V::Int(i32::from(op) - 3)),
                9 | 10 => s.push(V::Long(i64::from(op) - 9)),
                11..=13 => s.push(V::Float(f32::from(op) - 11.0)),
                14 | 15 => s.push(V::Double(f64::from(op) - 14.0)),
                16 => {
                    s.push(V::Int(i32::from(byte(1)? as i8)));
                    at += 1;
                }
                17 => {
                    s.push(V::Int(i32::from(short(1)? as i16)));
                    at += 2;
                }
                18 => {
                    s.push(class.constant(u16::from(byte(1)?))?);
                    at += 1;
                }
                19 | 20 => {
                    s.push(class.constant(short(1)?)?);
                    at += 2;
                }
                21..=25 => {
                    s.push(local!(byte(1)?).clone());
                    at += 1;
                }
                26..=45 => s.push(local!((op - 26) % 4).clone()),
                46..=53 => {
                    let (i, all) = (pop!(), pop!());
                    let (Some(i), V::List(all)) = (i.number(), all) else {
                        return Err("not an array".into());
                    };
                    let one = all.borrow().get(i as usize).cloned();
                    s.push(one.ok_or("out of the array")?);
                }
                54..=58 => {
                    *local!(byte(1)?) = pop!();
                    at += 1;
                }
                59..=78 => *local!((op - 59) % 4) = pop!(),
                79..=86 => {
                    let (v, i, all) = (pop!(), pop!(), pop!());
                    let (Some(i), V::List(all)) = (i.number(), all) else {
                        return Err("not an array".into());
                    };
                    let mut all = all.borrow_mut();
                    *all.get_mut(i as usize).ok_or("out of the array")? = v;
                }
                87 => drop(pop!()),
                88 => {
                    if !wide(&pop!()) {
                        pop!();
                    }
                }
                89 => {
                    let v = pop!();
                    s.extend([v.clone(), v]);
                }
                90 => {
                    let (a, b) = (pop!(), pop!());
                    s.extend([a.clone(), b, a]);
                }
                91 => {
                    let (a, b) = (pop!(), pop!());
                    if wide(&b) {
                        s.extend([a.clone(), b, a]);
                    } else {
                        let c = pop!();
                        s.extend([a.clone(), c, b, a]);
                    }
                }
                92 => {
                    let a = pop!();
                    if wide(&a) {
                        s.extend([a.clone(), a]);
                    } else {
                        let b = pop!();
                        s.extend([b.clone(), a.clone(), b, a]);
                    }
                }
                93 => {
                    let (a, b) = (pop!(), pop!());
                    if wide(&a) {
                        s.extend([a.clone(), b, a]);
                    } else {
                        let c = pop!();
                        s.extend([b.clone(), a.clone(), c, b, a]);
                    }
                }
                95 => {
                    let (a, b) = (pop!(), pop!());
                    s.extend([a, b]);
                }
                96..=115 | 120..=131 => {
                    let (b, a) = (pop!(), pop!());
                    s.push(two(op, &a, &b)?);
                }
                116..=119 => {
                    let v = match pop!() {
                        V::Int(n) => V::Int(n.wrapping_neg()),
                        V::Long(n) => V::Long(n.wrapping_neg()),
                        V::Float(n) => V::Float(-n),
                        V::Double(n) => V::Double(-n),
                        _ => V::Unknown,
                    };
                    s.push(v);
                }
                132 => {
                    add_to(local!(byte(1)?), i32::from(byte(2)? as i8));
                    at += 2;
                }
                133..=147 => {
                    let v = pop!();
                    s.push(into(op, &v));
                }
                148..=152 => {
                    let (b, a) = (pop!(), pop!());
                    s.push(match (a.number(), b.number()) {
                        (Some(a), Some(b)) => V::Int(match a.partial_cmp(&b) {
                            Some(o) => o as i32,
                            None if op == 149 || op == 151 => -1,
                            None => 1,
                        }),
                        _ => V::Unknown,
                    });
                }
                153..=166 | 198 | 199 => {
                    let b = match op {
                        159..=166 => pop!(),
                        198 | 199 => V::Null,
                        _ => V::Int(0),
                    };
                    let yes = decide(op, &pop!(), &b)?;
                    let by = i32::from(short(1)? as i16);
                    at = if yes { jump(by)? } else { from + 3 };
                }
                167 => at = jump(i32::from(short(1)? as i16))?,
                200 => at = jump(int(1)?)?,
                170 | 171 => {
                    let V::Int(v) = pop!() else {
                        return Err(UNDECIDED.into());
                    };
                    let pad = 4 - from % 4;
                    let (mut by, a) = (int(pad)?, int(pad + 4)?);
                    if op == 170 {
                        if (a..=int(pad + 8)?).contains(&v) {
                            let i = (i64::from(v) - i64::from(a)) as usize;
                            by = int(pad + 12 + i * 4)?;
                        }
                    } else {
                        for i in 0..usize::try_from(a).unwrap_or(0) {
                            if int(pad + 8 + i * 8)? == v {
                                by = int(pad + 12 + i * 8)?;
                                break;
                            }
                        }
                    }
                    at = jump(by)?;
                }
                172..=176 => return Ok(pop!()),
                177 => return Ok(V::Null),
                178 | 179 => {
                    let t = class.target(short(1)?)?;
                    at += 2;
                    let key = self.static_key(&t, deep);
                    if op == 178 {
                        let there = self.statics.get(&key).cloned();
                        s.push(there.unwrap_or(V::Unknown));
                    } else {
                        self.statics.insert(key, pop!());
                    }
                }
                180 => {
                    let t = class.target(short(1)?)?;
                    at += 2;
                    let v = pop!();
                    if matches!(v, V::Null) {
                        return Err("nothing there".into());
                    }
                    s.push(v.field(&t.name).unwrap_or(V::Unknown));
                }
                181 => {
                    let t = class.target(short(1)?)?;
                    at += 2;
                    let (v, o) = (pop!(), pop!());
                    match o {
                        V::Obj(o) => drop(o.fields.borrow_mut().insert(t.name, v)),
                        V::Null => return Err("nothing there".into()),
                        _ => {}
                    }
                }
                182..=185 => {
                    let t = class.target(short(1)?)?;
                    at += if op == 185 { 4 } else { 2 };
                    self.calls(op, &t, &mut s, forgives, deep)?;
                }
                186 => {
                    let v = self.dynamic(class, short(1)?, &mut s)?;
                    s.push(v);
                    at += 4;
                }
                187 => {
                    let name = class.class(short(1)?)?;
                    self.start(&name, deep);
                    s.push(self.make(&name));
                    at += 2;
                }
                188 | 189 => {
                    let n = pop!().number().ok_or(UNDECIDED)?;
                    if !(0.0..=MOST_VALUES as f64).contains(&n) {
                        return Err("an array too long".into());
                    }
                    let none = match (op, byte(1)?) {
                        (189, _) => V::Null,
                        (_, 6) => V::Float(0.0),
                        (_, 7) => V::Double(0.0),
                        (_, 11) => V::Long(0),
                        _ => V::Int(0),
                    };
                    s.push(V::list(vec![none; n as usize]));
                    at += if op == 189 { 2 } else { 1 };
                }
                190 => match pop!() {
                    V::List(all) => s.push(V::Int(all.borrow().len() as i32)),
                    _ => return Err("not an array".into()),
                },
                191 => return Err("it throws".into()),
                192 => at += 2,
                193 => {
                    let name = class.class(short(1)?)?;
                    at += 2;
                    let is = match pop!() {
                        V::Obj(o) => V::Int(i32::from(self.is_one(&o.class, &name))),
                        V::Null => V::Int(0),
                        _ => V::Unknown,
                    };
                    s.push(is);
                }
                194 | 195 => drop(pop!()),
                196 => {
                    let (inner, i) = (byte(1)?, short(2)?);
                    at = from + 4;
                    match inner {
                        21..=25 => s.push(local!(i).clone()),
                        54..=58 => *local!(i) = pop!(),
                        132 => {
                            add_to(local!(i), i32::from(short(4)? as i16));
                            at = from + 6;
                        }
                        _ => return Err("an instruction that is not run here".into()),
                    }
                }
                _ => return Err(format!("the instruction {op} is not run here")),
            }
        }
    }
}

/// The last so many of a stack.
fn taken(stack: &mut Vec<V>, count: usize) -> R<Vec<V>> {
    let from = stack.len().checked_sub(count).ok_or("an empty stack")?;
    Ok(stack.split_off(from))
}

/// A call to whatever a lambda is.
fn call_of(name: &str) -> Target {
    Target {
        class: "java/util/function/Function".into(),
        name: name.into(),
        kind: "(Ljava/lang/Object;)Ljava/lang/Object;".into(),
    }
}

/// Does it take two places?
fn wide(v: &V) -> bool {
    matches!(v, V::Long(_) | V::Double(_))
}

fn add_to(v: &mut V, by: i32) {
    *v = match v {
        V::Int(n) => V::Int(n.wrapping_add(by)),
        _ => V::Unknown,
    };
}

/// Does it go there?
fn decide(op: u8, a: &V, b: &V) -> R<bool> {
    if matches!(a, V::Unknown) || matches!(b, V::Unknown) {
        return Err(UNDECIDED.into());
    }
    if matches!(op, 165 | 166 | 198 | 199) {
        return Ok(a.same(b) == matches!(op, 165 | 198));
    }
    let (V::Int(a), V::Int(b)) = (a, b) else {
        return Err("not whole numbers".into());
    };
    Ok(match (op - 153) % 6 {
        0 => a == b,
        1 => a != b,
        2 => a < b,
        3 => a >= b,
        4 => a > b,
        _ => a <= b,
    })
}

/// What three numbers are used for: made, and read.
fn vector(name: &str, given: &[V]) -> Option<V> {
    let axes = [("x", 1), ("y", 2), ("z", 3)];
    match (name, given) {
        ("<init>", [V::Obj(o), ..]) => {
            let mut fields = o.fields.borrow_mut();
            for (axis, i) in axes {
                // one is for all three; none is 0
                let i = if given.len() == 2 { 1 } else { i };
                let one = given.get(i).cloned().unwrap_or(V::Float(0.0));
                fields.insert(axis.into(), one);
            }
            Some(V::Null)
        }
        ("x" | "y" | "z", [v]) => v.field(name),
        _ => sum(name, given),
    }
}

/// What is done with three numbers and three others, or one for all: it is written where the call
/// says, or on the first.
fn sum(name: &str, given: &[V]) -> Option<V> {
    let three = |v: &V| -> Option<[f64; 3]> {
        if let Some(n) = v.number() {
            return Some([n; 3]);
        }
        let [x, y, z] = ["x", "y", "z"].map(|a| v.field(a)?.number());
        Some([x?, y?, z?])
    };
    let one = given.first()?;
    let a = three(one)?;
    // what comes after: three numbers or one value, and then where it goes
    let (b, rest) = match given {
        [_, V::Float(x), V::Float(y), V::Float(z), rest @ ..] => {
            ([x, y, z].map(|n| f64::from(*n)), rest)
        }
        [_, b, rest @ ..] => (three(b)?, rest),
        _ => ([0.0; 3], &[][..]),
    };
    let (part, rest) = match (name, rest) {
        ("lerp", [t, rest @ ..]) => (t.number()?, rest),
        _ => (0.0, rest),
    };
    let out: [f64; 3] = match name {
        "set" => b,
        "add" => [0, 1, 2].map(|i| a[i] + b[i]),
        "sub" => [0, 1, 2].map(|i| a[i] - b[i]),
        "mul" => [0, 1, 2].map(|i| a[i] * b[i]),
        "div" => [0, 1, 2].map(|i| a[i] / b[i]),
        "lerp" => [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * part),
        "negate" => a.map(|n| -n),
        "zero" => [0.0; 3],
        _ => return None,
    };
    let to = rest.first().unwrap_or(one);
    for (axis, n) in ["x", "y", "z"].iter().zip(out) {
        to.write(axis, V::Float(n as f32));
    }
    Some(to.clone())
}

fn of_text(s: &Rc<str>, name: &str, given: &[V]) -> V {
    let number = given.get(1).and_then(V::number);
    match (name, given.get(1), number) {
        ("length", _, _) => V::Int(s.encode_utf16().count() as i32),
        ("charAt", _, Some(i)) => {
            let one = s.encode_utf16().nth(i as usize);
            one.map_or(V::Unknown, |c| V::Int(i32::from(c)))
        }
        ("isEmpty", _, _) => V::Int(i32::from(s.is_empty())),
        ("equals", Some(b), _) => V::Int(i32::from(given[0].same(b))),
        ("toString" | "intern", _, _) => given[0].clone(),
        ("concat", Some(V::Str(b)), _) => V::Str(format!("{s}{b}").into()),
        _ => V::Unknown,
    }
}

fn math(name: &str, given: &[V]) -> V {
    let Some(a) = given.first().and_then(V::number) else {
        return V::Unknown;
    };
    let n = match (name, given.get(1).and_then(V::number)) {
        ("sin", _) => a.sin(),
        ("cos", _) => a.cos(),
        ("tan", _) => a.tan(),
        ("sqrt", _) => a.sqrt(),
        ("abs", _) => a.abs(),
        ("floor", _) => a.floor(),
        ("ceil", _) => a.ceil(),
        ("signum", _) if a == 0.0 => 0.0,
        ("signum", _) => a.signum(),
        ("round", _) => return V::Int((a + 0.5).floor() as i32),
        ("floorMod", Some(b)) if b != 0.0 => return V::Int((a - (a / b).floor() * b) as i32),
        ("toRadians", _) => a.to_radians(),
        ("toDegrees", _) => a.to_degrees(),
        ("atan2", Some(b)) => a.atan2(b),
        ("pow", Some(b)) => a.powf(b),
        ("min", Some(b)) => a.min(b),
        ("max", Some(b)) => a.max(b),
        _ => return V::Unknown,
    };
    // these three are of the kind of what they are given
    match (name, &given[0]) {
        ("abs" | "min" | "max", V::Int(_)) => V::Int(n as i32),
        ("abs" | "min" | "max", V::Long(_)) => V::Long(n as i64),
        ("abs" | "min" | "max" | "signum", V::Float(_)) => V::Float(n as f32),
        _ => V::Double(n),
    }
}

/// A sum or the like, of two values of one kind.
fn two(op: u8, a: &V, b: &V) -> R<V> {
    const KINDS: &str = "values of two kinds";
    const ZERO: &str = "divided by 0";
    Ok(match (a, b) {
        (V::Long(a), V::Int(b)) => V::Long(match op {
            121 => a.wrapping_shl(*b as u32),
            123 => a.wrapping_shr(*b as u32),
            125 => (*a as u64).wrapping_shr(*b as u32) as i64,
            _ => return Err(KINDS.into()),
        }),
        (V::Int(a), V::Int(b)) => V::Int(match op {
            96 => a.wrapping_add(*b),
            100 => a.wrapping_sub(*b),
            104 => a.wrapping_mul(*b),
            108 if *b != 0 => a.wrapping_div(*b),
            112 if *b != 0 => a.wrapping_rem(*b),
            108 | 112 => return Err(ZERO.into()),
            120 => a.wrapping_shl(*b as u32),
            122 => a.wrapping_shr(*b as u32),
            124 => (*a as u32).wrapping_shr(*b as u32) as i32,
            126 => a & b,
            128 => a | b,
            130 => a ^ b,
            _ => return Err(KINDS.into()),
        }),
        (V::Long(a), V::Long(b)) => V::Long(match op {
            97 => a.wrapping_add(*b),
            101 => a.wrapping_sub(*b),
            105 => a.wrapping_mul(*b),
            109 if *b != 0 => a.wrapping_div(*b),
            113 if *b != 0 => a.wrapping_rem(*b),
            109 | 113 => return Err(ZERO.into()),
            127 => a & b,
            129 => a | b,
            131 => a ^ b,
            _ => return Err(KINDS.into()),
        }),
        (V::Float(a), V::Float(b)) => V::Float(match op {
            98 => a + b,
            102 => a - b,
            106 => a * b,
            110 => a / b,
            114 => a % b,
            _ => return Err(KINDS.into()),
        }),
        (V::Double(a), V::Double(b)) => V::Double(match op {
            99 => a + b,
            103 => a - b,
            107 => a * b,
            111 => a / b,
            115 => a % b,
            _ => return Err(KINDS.into()),
        }),
        _ => V::Unknown,
    })
}

/// A number as one of another kind.
fn into(op: u8, v: &V) -> V {
    let Some(n) = v.number() else {
        return V::Unknown;
    };
    match (op, v) {
        (133, V::Int(n)) => V::Long(i64::from(*n)),
        (134 | 137 | 144, _) => V::Float(n as f32),
        (135 | 138 | 141, _) => V::Double(n),
        (136, V::Long(n)) => V::Int(*n as i32),
        (139 | 142, _) => V::Int(n as i32),
        (140 | 143, _) => V::Long(n as i64),
        (145, V::Int(n)) => V::Int(i32::from(*n as i8)),
        (146, V::Int(n)) => V::Int(i32::from(*n as u16)),
        (147, V::Int(n)) => V::Int(i32::from(*n as i16)),
        _ => V::Unknown,
    }
}
