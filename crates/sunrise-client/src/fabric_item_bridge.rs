//! Bounded, opt-in recognition of straight-line Fabric item registrations across a closed set of mod classes.
//! Tracks immutable item identifiers and keys, including derived paths, within the manifest namespace.
//! No JVM, reflection, native code, or arbitrary method execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub path: String,
    pub stack: u8,
    /// Lowercase content-file spelling. An omitted rarity keeps the template's default.
    pub rarity: Option<&'static str>,
}
type Result<T> = std::result::Result<T, &'static str>;
pub(crate) const CLASS_LIMIT: usize = 1_048_576;
pub(crate) const ARCHIVE_CLASS_LIMIT: usize = 16;
pub(crate) const ARCHIVE_CODE_LIMIT: usize = 4 * 1_048_576;
const OBJECT: &str = "java/lang/Object";
const MOD: &str = "net/fabricmc/api/ModInitializer";
const ID: &str = "net/minecraft/resources/Identifier";
const KEY: &str = "net/minecraft/resources/ResourceKey";
const ITEM: &str = "net/minecraft/world/item/Item";
const RARITY: &str = "net/minecraft/world/item/Rarity";
const RARITY_DESC: &str = "Lnet/minecraft/world/item/Rarity;";
const PROPS: &str = "net/minecraft/world/item/Item$Properties";
const REG: &str = "net/minecraft/core/Registry";
const BUILTIN: &str = "net/minecraft/core/registries/BuiltInRegistries";
const REGISTRIES: &str = "net/minecraft/core/registries/Registries";

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or("size overflow")?;
        let out = self.data.get(self.pos..end).ok_or("truncated class")?;
        self.pos = end;
        Ok(out)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(
            self.take(2)?.try_into().map_err(|_| "u16")?,
        ))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(
            self.take(4)?.try_into().map_err(|_| "u32")?,
        ))
    }
    fn done(&self) -> bool {
        self.pos == self.data.len()
    }
}
#[derive(Clone, Debug)]
enum Cp {
    None,
    Utf(String),
    Int(i32),
    Class(u16),
    Str(u16),
    Nt(u16, u16),
    Member(u8, u16, u16),
}
struct Pool(Vec<Cp>);
impl Pool {
    fn read(r: &mut Reader<'_>) -> Result<Self> {
        let n = r.u16()? as usize;
        if n == 0 || n > 8192 {
            return Err("constant pool limit");
        }
        let mut cp = vec![Cp::None];
        while cp.len() < n {
            let tag = r.u8()?;
            let value = match tag {
                1 => {
                    let n = r.u16()? as usize;
                    Cp::Utf(
                        std::str::from_utf8(r.take(n)?)
                            .map_err(|_| "non-UTF8 constant")?
                            .to_owned(),
                    )
                }
                3 => Cp::Int(r.u32()? as i32),
                7 => Cp::Class(r.u16()?),
                8 => Cp::Str(r.u16()?),
                9..=11 => Cp::Member(tag, r.u16()?, r.u16()?),
                12 => Cp::Nt(r.u16()?, r.u16()?),
                // Reject unsupported constants instead of ignoring possible behavior.
                _ => return Err("unsupported constant tag"),
            };
            cp.push(value);
        }
        Ok(Self(cp))
    }
    fn at(&self, n: u16) -> Result<&Cp> {
        self.0.get(n as usize).ok_or("invalid constant index")
    }
    fn utf(&self, n: u16) -> Result<&str> {
        match self.at(n)? {
            Cp::Utf(s) => Ok(s),
            _ => Err("expected string"),
        }
    }
    fn class(&self, n: u16) -> Result<&str> {
        match self.at(n)? {
            Cp::Class(s) => self.utf(*s),
            _ => Err("expected class"),
        }
    }
    fn member(&self, n: u16, tag: u8) -> Result<(&str, &str, &str)> {
        match self.at(n)? {
            Cp::Member(t, c, nt) if *t == tag => match self.at(*nt)? {
                Cp::Nt(name, desc) => Ok((self.class(*c)?, self.utf(*name)?, self.utf(*desc)?)),
                _ => Err("expected name/type"),
            },
            _ => Err("unexpected member reference"),
        }
    }
    fn constant(&self, n: u16) -> Result<Value> {
        match self.at(n)? {
            Cp::Int(v) => Ok(Value::Int(*v)),
            Cp::Str(s) => Ok(Value::Text(self.utf(*s)?.into())),
            _ => Err("unsupported literal"),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Properties {
    key: Option<String>,
    stack: u8,
    rarity: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Value {
    This,
    Int(i32),
    Text(String),
    ItemRegistryKey,
    ItemRegistry,
    Id(String),
    Key(String),
    NewProps,
    NewItem,
    Rarity(&'static str),
    Properties(Properties),
    Item(Item),
    Registered,
}
fn pop(s: &mut Vec<Value>) -> Result<Value> {
    s.pop().ok_or("operand stack underflow")
}
// A properties builder cannot be stored, duplicated or passed to a helper.
// A chained setter consumes its argument and updates that same builder in place.
fn properties(s: &mut [Value]) -> Result<&mut Properties> {
    match s.last_mut() {
        Some(Value::Properties(props)) => Ok(props),
        _ => Err("expected item properties"),
    }
}
fn expect(s: &mut Vec<Value>, v: Value) -> Result<()> {
    if pop(s)? == v {
        Ok(())
    } else {
        Err("unexpected operand")
    }
}
const PATH_LIMIT: usize = 128;
fn path_ok(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= PATH_LIMIT
        && path.split('/').all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
        })
}
// Every Value::Id already belongs to the one checked manifest namespace.
// Validate each intermediate path, even when a later withPath would replace it.
fn identifier_call(s: &mut Vec<Value>, namespace: &str, name: &str, desc: &str) -> Result<Value> {
    match (name, desc) {
        ("getPath" | "getNamespace", "()Ljava/lang/String;") => {
            let Value::Id(path) = pop(s)? else {
                return Err("expected identifier receiver");
            };
            Ok(Value::Text(if name == "getPath" {
                path
            } else {
                namespace.into()
            }))
        }
        (
            "withPath" | "withPrefix" | "withSuffix",
            "(Ljava/lang/String;)Lnet/minecraft/resources/Identifier;",
        ) => {
            let Value::Text(part) = pop(s)? else {
                return Err("expected identifier path string");
            };
            let Value::Id(path) = pop(s)? else {
                return Err("expected identifier receiver");
            };
            if part.len() > PATH_LIMIT {
                return Err("invalid derived item path");
            }
            let path = match name {
                "withPrefix" => part + &path,
                "withSuffix" => path + &part,
                _ => part,
            };
            if !path_ok(&path) {
                return Err("invalid derived item path");
            }
            Ok(Value::Id(path))
        }
        _ => Err("unsupported Identifier method or descriptor"),
    }
}
fn code<'a>(r: &mut Reader<'a>, p: &Pool) -> Result<(&'a [u8], usize, usize)> {
    let mut found = None;
    let mut signature = false;
    let count = r.u16()?;
    for _ in 0..count {
        let name = p.utf(r.u16()?)?;
        let n = r.u32()? as usize;
        let data = r.take(n)?;
        if name == "Signature" && !signature {
            // Generic type metadata has no execution semantics. Validate its structure.
            let mut attr = Reader::new(data);
            p.utf(attr.u16()?)?;
            if !attr.done() {
                return Err("invalid Signature attribute");
            }
            signature = true;
            continue;
        }
        if name != "Code" || found.is_some() {
            return Err("unsupported method attribute");
        }
        let mut c = Reader::new(data);
        let stack = c.u16()? as usize;
        let locals = c.u16()? as usize;
        let n = c.u32()? as usize;
        if stack > 128 || locals > 128 || n > 16384 || n == 0 {
            return Err("method limit");
        }
        let bytes = c.take(n)?;
        if c.u16()? != 0 {
            return Err("exception handlers unsupported");
        }
        for _ in 0..c.u16()? {
            let attr = p.utf(c.u16()?)?;
            if !matches!(
                attr,
                "LineNumberTable" | "LocalVariableTable" | "LocalVariableTypeTable"
            ) {
                return Err("unsupported Code attribute");
            }
            let len = c.u32()? as usize;
            c.take(len)?;
        }
        if !c.done() {
            return Err("invalid Code attribute");
        }
        found = Some((bytes, stack, locals));
    }
    found.ok_or("missing Code")
}
// Static helper signatures deliberately exclude arrays, arbitrary objects and mutable properties.
#[derive(Clone, Copy)]
enum Kind {
    Int,
    Text,
    Item,
    Key,
    Id,
}
impl Kind {
    fn accepts(self, v: &Value) -> bool {
        matches!(
            (self, v),
            (Self::Int, Value::Int(_))
                | (Self::Text, Value::Text(_))
                | (Self::Item, Value::Registered)
                | (Self::Key, Value::Key(_))
                | (Self::Id, Value::Id(_))
        )
    }
}
fn signature(desc: &str) -> Result<(Vec<Kind>, Option<Kind>)> {
    let (params, ret) = desc
        .strip_prefix('(')
        .and_then(|s| s.split_once(')'))
        .ok_or("invalid signature")?;
    let mut params = params;
    let mut kinds = Vec::new();
    while !params.is_empty() {
        if kinds.len() >= 4 {
            return Err("helper parameter limit");
        }
        if let Some(t) = params.strip_prefix('I') {
            kinds.push(Kind::Int);
            params = t;
        } else if let Some(t) = params.strip_prefix("Ljava/lang/String;") {
            kinds.push(Kind::Text);
            params = t;
        } else if let Some(t) = params.strip_prefix("Lnet/minecraft/resources/ResourceKey;") {
            kinds.push(Kind::Key);
            params = t;
        } else if let Some(t) = params.strip_prefix("Lnet/minecraft/resources/Identifier;") {
            kinds.push(Kind::Id);
            params = t;
        } else {
            return Err("unsupported helper parameter");
        }
    }
    let ret = match ret {
        "V" => None,
        "I" => Some(Kind::Int),
        "Ljava/lang/String;" => Some(Kind::Text),
        "Lnet/minecraft/world/item/Item;" => Some(Kind::Item),
        "Lnet/minecraft/resources/ResourceKey;" => Some(Kind::Key),
        "Lnet/minecraft/resources/Identifier;" => Some(Kind::Id),
        _ => return Err("unsupported helper return"),
    };
    Ok((kinds, ret))
}
struct Method<'a> {
    name: String,
    desc: String,
    access: u16,
    bytes: &'a [u8],
    stack: usize,
    locals: usize,
}
struct Field {
    name: String,
    desc: String,
    access: u16,
    initial: Option<Value>,
}
struct Class<'a> {
    name: &'a str,
    access: u16,
    p: Pool,
    fields: Vec<Field>,
    main: Option<Method<'a>>,
    clinit: Option<Method<'a>>,
    helpers: Vec<Method<'a>>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    New,
    Initializing,
    Ready,
}
struct ClassState {
    phase: Phase,
    fields: Vec<Option<Value>>,
    used: Vec<bool>,
}
struct Vm<'classes, 'code> {
    classes: &'classes [Class<'code>],
    namespace: &'classes str,
    owners: Vec<usize>,
    delegates: Vec<u16>,
    states: Vec<ClassState>,
    items: Vec<Item>,
    budget: usize,
}
fn package(class: &str) -> &str {
    class.rsplit_once('/').map_or("", |(p, _)| p)
}
pub(crate) fn class_name_ok(class: &str) -> bool {
    !class.is_empty()
        && class.len() <= 256
        && class.split('/').all(|n| {
            let mut b = n.bytes();
            b.next()
                .is_some_and(|v| v.is_ascii_alphabetic() || v == b'_' || v == b'$')
                && b.all(|v| v.is_ascii_alphanumeric() || v == b'_' || v == b'$')
        })
        && ![
            "java/",
            "javax/",
            "jdk/",
            "sun/",
            "com/sun/",
            "net/minecraft/",
            "net/fabricmc/",
            "org/spongepowered/",
        ]
        .iter()
        .any(|p| class.starts_with(p))
}
impl<'classes, 'code> Vm<'classes, 'code> {
    // A package name alone does not confer package access across loaders.
    fn same_package(&self, a: usize, b: usize) -> bool {
        self.owners[a] == self.owners[b]
            && package(self.classes[a].name) == package(self.classes[b].name)
    }

    fn class_index(&self, caller: usize, owner: &str) -> Result<usize> {
        let index = self
            .classes
            .iter()
            .position(|c| c.name == owner)
            .ok_or("unresolved mod class")?;
        let from = self.owners[caller];
        let to = self.owners[index];
        if from != to && self.delegates[from] & (1u16 << to) == 0 {
            return Err("undeclared class dependency");
        }
        let target = &self.classes[index];
        if index != caller && target.access & 1 == 0 && !self.same_package(caller, index) {
            return Err("inaccessible mod class");
        }
        Ok(index)
    }
    fn member_access(&self, caller: usize, target: usize, access: u16) -> Result<()> {
        if caller == target
            || access & 1 != 0
            || (access & 2 == 0 && self.same_package(caller, target))
        {
            Ok(())
        } else {
            Err("inaccessible mod member")
        }
    }
    fn initialize(&mut self, index: usize, caller: Option<usize>, depth: usize) -> Result<()> {
        if depth >= 8 {
            return Err("class initialization depth");
        }
        match self.states[index].phase {
            Phase::Ready => return Ok(()),
            Phase::Initializing if caller == Some(index) => return Ok(()),
            Phase::Initializing => return Err("cyclic class initialization"),
            Phase::New => {}
        }
        self.states[index].phase = Phase::Initializing;
        let classes = self.classes;
        if let Some(m) = classes[index].clinit.as_ref() {
            self.run(index, m, Vec::new(), depth)?;
        }
        if self.states[index].fields.iter().any(|v| v.is_none()) {
            return Err("uninitialized mod field");
        }
        self.states[index].phase = Phase::Ready;
        Ok(())
    }
    fn run(
        &mut self,
        class_idx: usize,
        method: &Method<'code>,
        args: Vec<Value>,
        depth: usize,
    ) -> Result<Option<Value>> {
        if depth >= 8 {
            return Err("helper call depth");
        }
        let classes = self.classes;
        let class = &classes[class_idx];
        let p = &class.p;
        let (types, ret) = signature(&method.desc)?;
        if method.name == "onInitialize" {
            if !args.is_empty() || !types.is_empty() {
                return Err("initializer arguments");
            }
        } else if args.len() != types.len() || !args.iter().zip(types).all(|(v, t)| t.accepts(v)) {
            return Err("invalid helper arguments");
        }
        let mut r = Reader::new(method.bytes);
        let mut s = Vec::new();
        let mut local = vec![None; method.locals];
        if method.name == "onInitialize" {
            *local.get_mut(0).ok_or("missing this")? = Some(Value::This);
        } else {
            for (idx, arg) in args.into_iter().enumerate() {
                *local.get_mut(idx).ok_or("missing parameter local")? = Some(arg);
            }
        }
        while !r.done() {
            self.budget = self.budget.checked_sub(1).ok_or("instruction budget")?;
            let op = r.u8()?;
            match op {
                0x00 => (), // nop
                0x02..=0x08 => s.push(Value::Int(op as i32 - 3)),
                0x10 => s.push(Value::Int(r.u8()? as i8 as i32)),
                0x11 => s.push(Value::Int(r.u16()? as i16 as i32)),
                0x12 | 0x13 => {
                    let n = if op == 0x12 { r.u8()? as u16 } else { r.u16()? };
                    s.push(p.constant(n)?);
                }
                0x15 | 0x19 | 0x1a..=0x1d | 0x2a..=0x2d => {
                    let i = match op {
                        0x15 | 0x19 => r.u8()? as usize,
                        0x1a..=0x1d => (op - 0x1a) as usize,
                        _ => (op - 0x2a) as usize,
                    };
                    let v = local.get(i).and_then(Option::as_ref).ok_or("unset local")?;
                    let integer = op == 0x15 || (0x1a..=0x1d).contains(&op);
                    if integer != matches!(v, Value::Int(_)) {
                        return Err("local type mismatch");
                    }
                    s.push(v.clone());
                }
                0x36 | 0x3a | 0x3b..=0x3e | 0x4b..=0x4e => {
                    let i = match op {
                        0x36 | 0x3a => r.u8()? as usize,
                        0x3b..=0x3e => (op - 0x3b) as usize,
                        _ => (op - 0x4b) as usize,
                    };
                    let v = pop(&mut s)?;
                    let integer = op == 0x36 || (0x3b..=0x3e).contains(&op);
                    if (i == 0 && method.name == "onInitialize")
                        || integer != matches!(v, Value::Int(_))
                        || !matches!(
                            v,
                            Value::Int(_)
                                | Value::Text(_)
                                | Value::Id(_)
                                | Value::Key(_)
                                | Value::ItemRegistry
                                | Value::ItemRegistryKey
                                | Value::Registered
                        )
                    {
                        return Err("mutable or unsupported local");
                    }
                    *local.get_mut(i).ok_or("invalid local")? = Some(v);
                }
                0x57 => expect(&mut s, Value::Registered)?,
                0x59 => {
                    let v = s.last().ok_or("empty dup")?;
                    if !matches!(v, Value::NewProps | Value::NewItem) {
                        return Err("unsupported dup");
                    }
                    s.push(v.clone());
                }
                0x60 | 0x64 | 0x68 | 0x6c | 0x70 | 0x78 | 0x7a | 0x7c | 0x7e | 0x80 | 0x82 => {
                    let Value::Int(b) = pop(&mut s)? else {
                        return Err("expected int");
                    };
                    let Value::Int(a) = pop(&mut s)? else {
                        return Err("expected int");
                    };
                    s.push(Value::Int(match op {
                        0x60 => a.wrapping_add(b),
                        0x64 => a.wrapping_sub(b),
                        0x68 => a.wrapping_mul(b),
                        0x6c | 0x70 if b == 0 => return Err("division by zero"),
                        0x6c => a.wrapping_div(b),
                        0x70 => a.wrapping_rem(b),
                        0x78 => a.wrapping_shl(b as u32),
                        0x7a => a.wrapping_shr(b as u32),
                        0x7c => (a as u32).wrapping_shr(b as u32) as i32,
                        0x7e => a & b,
                        0x80 => a | b,
                        0x82 => a ^ b,
                        _ => unreachable!(),
                    }));
                }
                0x84 => {
                    let index = usize::from(r.u8()?);
                    let delta = i32::from(r.u8()? as i8);
                    let Some(Some(Value::Int(value))) = local.get_mut(index) else {
                        return Err("expected initialized int local");
                    };
                    *value = value.wrapping_add(delta);
                }
                0xb2 => match p.member(r.u16()?, 9)? {
                    (RARITY, name, RARITY_DESC) => {
                        let rarity = match name {
                            "COMMON" => "common",
                            "UNCOMMON" => "uncommon",
                            "RARE" => "rare",
                            "EPIC" => "epic",
                            _ => return Err("unsupported rarity constant"),
                        };
                        s.push(Value::Rarity(rarity));
                    }
                    (RARITY, _, _) | (_, _, RARITY_DESC) => return Err("invalid rarity field"),
                    (REGISTRIES, "ITEM", "Lnet/minecraft/resources/ResourceKey;") => {
                        s.push(Value::ItemRegistryKey)
                    }
                    (
                        BUILTIN,
                        "ITEM",
                        "Lnet/minecraft/core/DefaultedRegistry;" | "Lnet/minecraft/core/Registry;",
                    ) => s.push(Value::ItemRegistry),
                    (
                        owner,
                        name,
                        desc @ ("Lnet/minecraft/world/item/Item;"
                        | "Lnet/minecraft/resources/Identifier;"
                        | "Lnet/minecraft/resources/ResourceKey;"
                        | "Ljava/lang/String;"
                        | "I"),
                    ) => {
                        let target = self.class_index(class_idx, owner)?;
                        let idx = classes[target]
                            .fields
                            .iter()
                            .position(|f| f.name == name && f.desc == desc)
                            .ok_or("unknown mod field")?;
                        self.member_access(class_idx, target, classes[target].fields[idx].access)?;
                        self.initialize(target, Some(class_idx), depth + 1)?;
                        let value = self.states[target].fields[idx]
                            .clone()
                            .ok_or("uninitialized mod field")?;
                        s.push(value);
                    }
                    _ => return Err("unsupported field"),
                },
                0xb3 => {
                    let (owner, name, desc) = p.member(r.u16()?, 9)?;
                    if owner != class.name || method.name != "<clinit>" {
                        return Err("unsupported field store");
                    }
                    let kind = match desc {
                        "Lnet/minecraft/world/item/Item;" => Kind::Item,
                        "Lnet/minecraft/resources/Identifier;" => Kind::Id,
                        "Lnet/minecraft/resources/ResourceKey;" => Kind::Key,
                        _ => return Err("unsupported field store"),
                    };
                    let value = pop(&mut s)?;
                    if !kind.accepts(&value) {
                        return Err("static field type mismatch");
                    }
                    let idx = class
                        .fields
                        .iter()
                        .position(|f| f.name == name && f.desc == desc)
                        .ok_or("unknown mod field")?;
                    if self.states[class_idx].fields[idx].replace(value).is_some() {
                        return Err("duplicate mod field assignment");
                    }
                }
                0xbb => match p.class(r.u16()?)? {
                    PROPS => s.push(Value::NewProps),
                    ITEM => s.push(Value::NewItem),
                    _ => return Err("unsupported allocation"),
                },
                0xb7 => match p.member(r.u16()?, 10)? {
                    (PROPS, "<init>", "()V") => {
                        expect(&mut s, Value::NewProps)?;
                        expect(&mut s, Value::NewProps)?;
                        s.push(Value::Properties(Properties {
                            key: None,
                            stack: 64,
                            rarity: None,
                        }));
                    }
                    (ITEM, "<init>", "(Lnet/minecraft/world/item/Item$Properties;)V") => {
                        let Value::Properties(Properties {
                            key: Some(path),
                            stack,
                            rarity,
                        }) = pop(&mut s)?
                        else {
                            return Err("missing item key");
                        };
                        expect(&mut s, Value::NewItem)?;
                        expect(&mut s, Value::NewItem)?;
                        s.push(Value::Item(Item {
                            path,
                            stack,
                            rarity,
                        }));
                    }
                    _ => return Err("unsupported constructor"),
                },
                0xb6 => match p.member(r.u16()?, 10)? {
                    (ID, name, desc) => {
                        let result = identifier_call(&mut s, self.namespace, name, desc)?;
                        s.push(result);
                    }
                    (
                        PROPS,
                        "setId",
                        "(Lnet/minecraft/resources/ResourceKey;)Lnet/minecraft/world/item/Item$Properties;",
                    ) => {
                        let Value::Key(key) = pop(&mut s)? else {
                            return Err("missing key");
                        };
                        let props = properties(&mut s)?;
                        if props.key.is_some() {
                            return Err("duplicate/invalid setId");
                        }
                        props.key = Some(key);
                    }
                    (PROPS, "stacksTo", "(I)Lnet/minecraft/world/item/Item$Properties;") => {
                        let Value::Int(n) = pop(&mut s)? else {
                            return Err("expected stack size");
                        };
                        if !(1..=99).contains(&n) {
                            return Err("stack size out of range");
                        }
                        properties(&mut s)?.stack = n as u8;
                    }
                    (
                        PROPS,
                        "rarity",
                        "(Lnet/minecraft/world/item/Rarity;)Lnet/minecraft/world/item/Item$Properties;",
                    ) => {
                        let Value::Rarity(rarity) = pop(&mut s)? else {
                            return Err("expected rarity constant");
                        };
                        let props = properties(&mut s)?;
                        if props.rarity.is_some() {
                            return Err("duplicate item rarity");
                        }
                        props.rarity = Some(rarity);
                    }
                    (PROPS, "rarity", _) => return Err("unsupported rarity signature"),
                    _ => return Err("unsupported virtual call"),
                },
                0xb8 => {
                    let n = r.u16()?;
                    // Registry is an interface, its static call has an InterfaceMethodref.
                    let member = p.member(n, 10).or_else(|_| p.member(n, 11))?;
                    if (member.0 == REG) != p.member(n, 11).is_ok() {
                        return Err("invalid static method reference kind");
                    }
                    match member {
                        (
                            ID,
                            "fromNamespaceAndPath",
                            "(Ljava/lang/String;Ljava/lang/String;)Lnet/minecraft/resources/Identifier;",
                        ) => {
                            let Value::Text(path) = pop(&mut s)? else {
                                return Err("expected path");
                            };
                            let Value::Text(ns) = pop(&mut s)? else {
                                return Err("expected namespace");
                            };
                            if ns != self.namespace || !path_ok(&path) {
                                return Err("foreign or invalid item path");
                            }
                            s.push(Value::Id(path));
                        }
                        (
                            ID,
                            "parse",
                            "(Ljava/lang/String;)Lnet/minecraft/resources/Identifier;",
                        ) => {
                            let Value::Text(id) = pop(&mut s)? else {
                                return Err("expected identifier");
                            };
                            let (ns, path) = id.split_once(':').ok_or("missing namespace")?;
                            if ns.is_empty() || ns != self.namespace || !path_ok(path) {
                                return Err("foreign or invalid item path");
                            }
                            s.push(Value::Id(path.into()));
                        }
                        (
                            KEY,
                            "create",
                            "(Lnet/minecraft/resources/ResourceKey;Lnet/minecraft/resources/Identifier;)Lnet/minecraft/resources/ResourceKey;",
                        ) => {
                            let Value::Id(path) = pop(&mut s)? else {
                                return Err("expected identifier");
                            };
                            expect(&mut s, Value::ItemRegistryKey)?;
                            s.push(Value::Key(path));
                        }
                        (REG, "register", desc) => {
                            let Value::Item(item) = pop(&mut s)? else {
                                return Err("expected plain item");
                            };
                            let registered = match (desc, pop(&mut s)?) {
                                (
                                    "(Lnet/minecraft/core/Registry;Lnet/minecraft/resources/ResourceKey;Ljava/lang/Object;)Ljava/lang/Object;",
                                    Value::Key(key),
                                ) => key,
                                (
                                    "(Lnet/minecraft/core/Registry;Lnet/minecraft/resources/Identifier;Ljava/lang/Object;)Ljava/lang/Object;",
                                    Value::Id(id),
                                ) => id,
                                _ => {
                                    return Err(
                                        "unsupported Registry.register signature or argument",
                                    );
                                }
                            };
                            if registered != item.path {
                                return Err("item registration ID mismatch");
                            }
                            expect(&mut s, Value::ItemRegistry)?;
                            if self.items.len() >= 64
                                || self.items.iter().any(|i| i.path == item.path)
                            {
                                return Err("duplicate or too many items");
                            }
                            self.items.push(item);
                            s.push(Value::Registered);
                        }
                        (owner, name, desc) => {
                            let target = self.class_index(class_idx, owner)?;
                            let idx = classes[target]
                                .helpers
                                .iter()
                                .position(|m| m.name == name && m.desc == desc)
                                .ok_or("unsupported static helper call")?;
                            let callee = &classes[target].helpers[idx];
                            self.member_access(class_idx, target, callee.access)?;
                            let (kinds, _) = signature(desc)?;
                            let mut args = Vec::with_capacity(kinds.len());
                            for kind in kinds.iter().rev() {
                                let arg = pop(&mut s)?;
                                if !kind.accepts(&arg) {
                                    return Err("helper argument type");
                                }
                                args.push(arg);
                            }
                            args.reverse();
                            self.initialize(target, Some(class_idx), depth + 1)?;
                            self.states[target].used[idx] = true;
                            if let Some(value) = self.run(target, callee, args, depth + 1)? {
                                s.push(value);
                            }
                        }
                    }
                }
                0xc0 => {
                    if p.class(r.u16()?)? != ITEM {
                        return Err("unsupported checkcast");
                    }
                    expect(&mut s, Value::Registered)?;
                    s.push(Value::Registered);
                }
                0xac | 0xb0 | 0xb1 => {
                    if !r.done() {
                        return Err("trailing code after return");
                    }
                    let result = match (op, ret) {
                        (0xb1, None) => None,
                        (0xac, Some(Kind::Int)) => Some(pop(&mut s)?),
                        (0xb0, Some(Kind::Item | Kind::Key | Kind::Id | Kind::Text)) => {
                            Some(pop(&mut s)?)
                        }
                        _ => return Err("invalid return type"),
                    };
                    if !s.is_empty()
                        || result
                            .as_ref()
                            .is_some_and(|x| !ret.is_some_and(|k| k.accepts(x)))
                    {
                        return Err("invalid return stack");
                    }
                    return Ok(result);
                }
                _ => return Err("unsupported instruction"),
            }
            if s.len() > method.stack {
                return Err("operand stack limit");
            }
        }
        Err("missing return")
    }
}
// Parse a closed set of plain classes. Only the designated entrypoint implements ModInitializer.
fn parse_class<'a>(bytes: &'a [u8], class: &'a str, entry: bool) -> Result<Class<'a>> {
    if bytes.len() > CLASS_LIMIT {
        return Err("class too large");
    }
    if !class_name_ok(class) {
        return Err("invalid or reserved class name");
    }
    let mut r = Reader::new(bytes);
    if r.u32()? != 0xcafebabe || r.u16()? != 0 || !(52..=70).contains(&r.u16()?) {
        return Err("unsupported class version");
    }
    let p = Pool::read(&mut r)?;
    let flags = r.u16()?;
    if flags & !0x0031 != 0
        || (entry && flags & 1 == 0)
        || p.class(r.u16()?)? != class
        || p.class(r.u16()?)? != OBJECT
    {
        return Err("unsupported mod class");
    }
    let interfaces = r.u16()?;
    if entry {
        if interfaces != 1 || p.class(r.u16()?)? != MOD {
            return Err("unsupported entrypoint interfaces");
        }
    } else if interfaces != 0 {
        return Err("unsupported helper interfaces");
    }
    let field_count = r.u16()?;
    if field_count > 64 {
        return Err("field limit");
    }
    let mut fields: Vec<Field> = Vec::new();
    for _ in 0..field_count {
        let access = r.u16()?;
        let name = p.utf(r.u16()?)?;
        let desc = p.utf(r.u16()?)?;
        if !matches!(access, 0x0018 | 0x0019 | 0x001a | 0x001c)
            || name.is_empty()
            || fields.iter().any(|f| f.name == name)
        {
            return Err("unsupported mod field");
        }
        let attributes = r.u16()?;
        let initial = match desc {
            "Lnet/minecraft/world/item/Item;"
            | "Lnet/minecraft/resources/Identifier;"
            | "Lnet/minecraft/resources/ResourceKey;"
                if attributes == 0 =>
            {
                None
            }
            "Lnet/minecraft/resources/ResourceKey;" if attributes == 1 => {
                if p.utf(r.u16()?)? != "Signature"
                    || r.u32()? != 2
                    || p.utf(r.u16()?)?
                        != "Lnet/minecraft/resources/ResourceKey<Lnet/minecraft/world/item/Item;>;"
                {
                    return Err("unsupported ResourceKey field signature");
                }
                None
            }
            "I" | "Ljava/lang/String;" if attributes == 1 => {
                // Only literal JVM ConstantValue, never computed/static mutable values.
                if p.utf(r.u16()?)? != "ConstantValue" || r.u32()? != 2 {
                    return Err("unsupported constant field");
                }
                let value = p.constant(r.u16()?)?;
                if !matches!(
                    (desc, &value),
                    ("I", Value::Int(_)) | ("Ljava/lang/String;", Value::Text(_))
                ) {
                    return Err("constant field type mismatch");
                }
                Some(value)
            }
            _ => return Err("unsupported mod field type"),
        };
        fields.push(Field {
            name: name.into(),
            desc: desc.into(),
            access,
            initial,
        });
    }
    let method_count = r.u16()?;
    if !(1..=19).contains(&method_count) {
        return Err("method count limit");
    }
    let mut ctor = false;
    let mut main = None;
    let mut clinit = None;
    let mut helpers: Vec<Method<'_>> = Vec::new();
    for _ in 0..method_count {
        let access = r.u16()?;
        let name = p.utf(r.u16()?)?;
        let desc = p.utf(r.u16()?)?;
        let (bytes, stack, locals) = code(&mut r, &p)?;
        let method = Method {
            name: name.into(),
            desc: desc.into(),
            access,
            bytes,
            stack,
            locals,
        };
        match name {
            "<init>"
                if !ctor
                    && desc == "()V"
                    && ((entry && access == 1) || (!entry && matches!(access, 0 | 1 | 2 | 4))) =>
            {
                let mut c = Reader::new(bytes);
                if c.u8()? != 0x2a
                    || c.u8()? != 0xb7
                    || p.member(c.u16()?, 10)? != (OBJECT, "<init>", "()V")
                    || c.u8()? != 0xb1
                    || !c.done()
                    || stack < 1
                    || locals < 1
                {
                    return Err("nontrivial constructor");
                }
                ctor = true;
            }
            "onInitialize" if entry && main.is_none() && access == 1 && desc == "()V" => {
                main = Some(method)
            }
            "<clinit>" if clinit.is_none() && access == 0x0008 && desc == "()V" => {
                clinit = Some(method)
            }
            name if !name.is_empty()
                && !name.starts_with('<')
                && name != "onInitialize"
                && matches!(access, 0x0008 | 0x0009 | 0x000a | 0x000c) =>
            {
                signature(desc)?;
                if helpers.len() >= 16 || helpers.iter().any(|m| m.name == name && m.desc == desc) {
                    return Err("duplicate or too many helpers");
                }
                helpers.push(method);
            }
            _ => return Err("unsupported method"),
        }
    }
    for _ in 0..r.u16()? {
        let attr = p.utf(r.u16()?)?;
        let n = r.u32()? as usize;
        let mut info = Reader::new(r.take(n)?);
        match attr {
            "SourceFile" => {
                p.utf(info.u16()?)?;
            }
            "InnerClasses" => {
                for _ in 0..info.u16()? {
                    p.class(info.u16()?)?;
                    let outer = info.u16()?;
                    if outer != 0 {
                        p.class(outer)?;
                    }
                    let name = info.u16()?;
                    if name != 0 {
                        p.utf(name)?;
                    }
                    info.u16()?;
                }
            }
            _ => return Err("unsupported class attribute"),
        }
        if !info.done() {
            return Err("invalid class attribute");
        }
    }
    if !ctor || !r.done() || (entry && main.is_none()) {
        return Err("invalid class structure");
    }
    Ok(Class {
        name: class,
        access: flags,
        p,
        fields,
        main,
        clinit,
        helpers,
    })
}

/// Translate one entrypoint and a bounded closed archive of plain mod classes.
/// All code is symbolically evaluated; unsupported calls, inaccessible references, cycles
/// between static initializers, unvisited classes and unused helpers reject the entire result.
pub fn translate_classes(
    inputs: &[(&str, &[u8])],
    entrypoint: &str,
    namespace: &str,
) -> Result<Vec<Item>> {
    translate_units(
        &[ClassUnit {
            classes: inputs,
            dependencies: &[],
        }],
        entrypoint,
        namespace,
    )
}

/// One resolved code archive. Dependency indices must come from the host's
/// validated plan, never from class bytecode. Unit zero owns the entrypoint.
pub(crate) struct ClassUnit<'a> {
    pub(crate) classes: &'a [(&'a str, &'a [u8])],
    pub(crate) dependencies: &'a [usize],
}

/// Translate one root plus helper libraries, with the same aggregate limits
/// as a single archive. Reject ambiguous ownership before any initialization.
/// The delegation graph is never traversed recursively, even for cycles.
pub(crate) fn translate_units(
    units: &[ClassUnit<'_>],
    entrypoint: &str,
    namespace: &str,
) -> Result<Vec<Item>> {
    if units.is_empty() || units.len() > ARCHIVE_CLASS_LIMIT || units.len() > u16::BITS as usize {
        return Err("archive class limit");
    }
    let mut delegates = Vec::with_capacity(units.len());
    let mut count = 0;
    for (id, unit) in units.iter().enumerate() {
        if unit.classes.is_empty() || unit.classes.len() > ARCHIVE_CLASS_LIMIT - count {
            return Err("archive class limit");
        }
        count += unit.classes.len();
        if unit.dependencies.len() >= units.len() {
            return Err("invalid class delegation");
        }
        let mut mask = 0u16;
        for &dep in unit.dependencies {
            if dep >= units.len() || dep == id || mask & (1u16 << dep) != 0 {
                return Err("invalid class delegation");
            }
            mask |= 1u16 << dep;
        }
        delegates.push(mask);
    }
    let mut total = 0usize;
    let mut classes = Vec::with_capacity(count);
    let mut owners = Vec::with_capacity(count);
    for (id, unit) in units.iter().enumerate() {
        for &(name, bytes) in unit.classes {
            total = total
                .checked_add(bytes.len())
                .ok_or("archive code size overflow")?;
            if total > ARCHIVE_CODE_LIMIT {
                return Err("archive code limit");
            }
            if classes.iter().any(|c: &Class<'_>| c.name == name) {
                return Err("duplicate mod class");
            }
            if id != 0 && name == entrypoint {
                return Err("entrypoint outside root");
            }
            classes.push(parse_class(bytes, name, name == entrypoint)?);
            owners.push(id);
        }
    }
    let root = classes
        .iter()
        .position(|c| c.name == entrypoint)
        .ok_or("missing entrypoint class")?;
    let states = classes
        .iter()
        .map(|c| ClassState {
            phase: Phase::New,
            fields: c.fields.iter().map(|f| f.initial.clone()).collect(),
            used: vec![false; c.helpers.len()],
        })
        .collect();
    let mut vm = Vm {
        classes: &classes,
        owners,
        delegates,
        namespace,
        states,
        items: Vec::new(),
        budget: 32_768,
    };
    vm.initialize(root, None, 0)?;
    vm.run(
        root,
        classes[root].main.as_ref().ok_or("no initializer")?,
        Vec::new(),
        0,
    )?;
    if vm.items.is_empty()
        || vm
            .states
            .iter()
            .any(|s| s.phase != Phase::Ready || s.used.iter().any(|v| !*v))
    {
        return Err("no registrations, unused class or unused helper");
    }
    Ok(vm.items)
}

#[cfg(test)]
fn translate(bytes: &[u8], class: &str, namespace: &str) -> Result<Vec<Item>> {
    translate_classes(&[(class, bytes)], class, namespace)
}

#[cfg(test)]
pub(crate) const PROBE_CLASS: &[u8] = &[
    202, 254, 186, 190, 0, 0, 0, 65, 0, 66, 10, 0, 2, 0, 3, 7, 0, 4, 12, 0, 5, 0, 6, 1, 0, 16, 106,
    97, 118, 97, 47, 108, 97, 110, 103, 47, 79, 98, 106, 101, 99, 116, 1, 0, 6, 60, 105, 110, 105,
    116, 62, 1, 0, 3, 40, 41, 86, 9, 0, 8, 0, 9, 7, 0, 10, 12, 0, 11, 0, 12, 1, 0, 40, 110, 101,
    116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 99, 111, 114, 101, 47, 114, 101, 103,
    105, 115, 116, 114, 105, 101, 115, 47, 82, 101, 103, 105, 115, 116, 114, 105, 101, 115, 1, 0,
    4, 73, 84, 69, 77, 1, 0, 37, 76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116,
    47, 114, 101, 115, 111, 117, 114, 99, 101, 115, 47, 82, 101, 115, 111, 117, 114, 99, 101, 75,
    101, 121, 59, 8, 0, 14, 1, 0, 9, 106, 97, 114, 95, 112, 114, 111, 98, 101, 8, 0, 16, 1, 0, 11,
    99, 111, 98, 97, 108, 116, 95, 99, 104, 105, 112, 10, 0, 18, 0, 19, 7, 0, 20, 12, 0, 21, 0, 22,
    1, 0, 34, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 114, 101, 115, 111,
    117, 114, 99, 101, 115, 47, 73, 100, 101, 110, 116, 105, 102, 105, 101, 114, 1, 0, 20, 102,
    114, 111, 109, 78, 97, 109, 101, 115, 112, 97, 99, 101, 65, 110, 100, 80, 97, 116, 104, 1, 0,
    74, 40, 76, 106, 97, 118, 97, 47, 108, 97, 110, 103, 47, 83, 116, 114, 105, 110, 103, 59, 76,
    106, 97, 118, 97, 47, 108, 97, 110, 103, 47, 83, 116, 114, 105, 110, 103, 59, 41, 76, 110, 101,
    116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 114, 101, 115, 111, 117, 114, 99, 101,
    115, 47, 73, 100, 101, 110, 116, 105, 102, 105, 101, 114, 59, 10, 0, 24, 0, 25, 7, 0, 26, 12,
    0, 27, 0, 28, 1, 0, 35, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 114,
    101, 115, 111, 117, 114, 99, 101, 115, 47, 82, 101, 115, 111, 117, 114, 99, 101, 75, 101, 121,
    1, 0, 6, 99, 114, 101, 97, 116, 101, 1, 0, 112, 40, 76, 110, 101, 116, 47, 109, 105, 110, 101,
    99, 114, 97, 102, 116, 47, 114, 101, 115, 111, 117, 114, 99, 101, 115, 47, 82, 101, 115, 111,
    117, 114, 99, 101, 75, 101, 121, 59, 76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97,
    102, 116, 47, 114, 101, 115, 111, 117, 114, 99, 101, 115, 47, 73, 100, 101, 110, 116, 105, 102,
    105, 101, 114, 59, 41, 76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47,
    114, 101, 115, 111, 117, 114, 99, 101, 115, 47, 82, 101, 115, 111, 117, 114, 99, 101, 75, 101,
    121, 59, 9, 0, 30, 0, 31, 7, 0, 32, 12, 0, 11, 0, 33, 1, 0, 47, 110, 101, 116, 47, 109, 105,
    110, 101, 99, 114, 97, 102, 116, 47, 99, 111, 114, 101, 47, 114, 101, 103, 105, 115, 116, 114,
    105, 101, 115, 47, 66, 117, 105, 108, 116, 73, 110, 82, 101, 103, 105, 115, 116, 114, 105, 101,
    115, 1, 0, 38, 76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 99, 111,
    114, 101, 47, 68, 101, 102, 97, 117, 108, 116, 101, 100, 82, 101, 103, 105, 115, 116, 114, 121,
    59, 7, 0, 35, 1, 0, 29, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 119,
    111, 114, 108, 100, 47, 105, 116, 101, 109, 47, 73, 116, 101, 109, 7, 0, 37, 1, 0, 40, 110,
    101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 119, 111, 114, 108, 100, 47, 105,
    116, 101, 109, 47, 73, 116, 101, 109, 36, 80, 114, 111, 112, 101, 114, 116, 105, 101, 115, 10,
    0, 36, 0, 3, 10, 0, 36, 0, 40, 12, 0, 41, 0, 42, 1, 0, 5, 115, 101, 116, 73, 100, 1, 0, 81, 40,
    76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 114, 101, 115, 111, 117,
    114, 99, 101, 115, 47, 82, 101, 115, 111, 117, 114, 99, 101, 75, 101, 121, 59, 41, 76, 110,
    101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 119, 111, 114, 108, 100, 47, 105,
    116, 101, 109, 47, 73, 116, 101, 109, 36, 80, 114, 111, 112, 101, 114, 116, 105, 101, 115, 59,
    10, 0, 36, 0, 44, 12, 0, 45, 0, 46, 1, 0, 8, 115, 116, 97, 99, 107, 115, 84, 111, 1, 0, 45, 40,
    73, 41, 76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 119, 111, 114,
    108, 100, 47, 105, 116, 101, 109, 47, 73, 116, 101, 109, 36, 80, 114, 111, 112, 101, 114, 116,
    105, 101, 115, 59, 10, 0, 34, 0, 48, 12, 0, 5, 0, 49, 1, 0, 45, 40, 76, 110, 101, 116, 47, 109,
    105, 110, 101, 99, 114, 97, 102, 116, 47, 119, 111, 114, 108, 100, 47, 105, 116, 101, 109, 47,
    73, 116, 101, 109, 36, 80, 114, 111, 112, 101, 114, 116, 105, 101, 115, 59, 41, 86, 11, 0, 51,
    0, 52, 7, 0, 53, 12, 0, 54, 0, 55, 1, 0, 27, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114,
    97, 102, 116, 47, 99, 111, 114, 101, 47, 82, 101, 103, 105, 115, 116, 114, 121, 1, 0, 8, 114,
    101, 103, 105, 115, 116, 101, 114, 1, 0, 104, 40, 76, 110, 101, 116, 47, 109, 105, 110, 101,
    99, 114, 97, 102, 116, 47, 99, 111, 114, 101, 47, 82, 101, 103, 105, 115, 116, 114, 121, 59,
    76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 114, 101, 115, 111, 117,
    114, 99, 101, 115, 47, 82, 101, 115, 111, 117, 114, 99, 101, 75, 101, 121, 59, 76, 106, 97,
    118, 97, 47, 108, 97, 110, 103, 47, 79, 98, 106, 101, 99, 116, 59, 41, 76, 106, 97, 118, 97,
    47, 108, 97, 110, 103, 47, 79, 98, 106, 101, 99, 116, 59, 8, 0, 57, 1, 0, 10, 97, 109, 98, 101,
    114, 95, 99, 104, 105, 112, 7, 0, 59, 1, 0, 17, 98, 114, 105, 100, 103, 101, 112, 114, 111, 98,
    101, 47, 80, 114, 111, 98, 101, 7, 0, 61, 1, 0, 31, 110, 101, 116, 47, 102, 97, 98, 114, 105,
    99, 109, 99, 47, 97, 112, 105, 47, 77, 111, 100, 73, 110, 105, 116, 105, 97, 108, 105, 122,
    101, 114, 1, 0, 4, 67, 111, 100, 101, 1, 0, 12, 111, 110, 73, 110, 105, 116, 105, 97, 108, 105,
    122, 101, 1, 0, 12, 73, 110, 110, 101, 114, 67, 108, 97, 115, 115, 101, 115, 1, 0, 10, 80, 114,
    111, 112, 101, 114, 116, 105, 101, 115, 0, 49, 0, 58, 0, 2, 0, 1, 0, 60, 0, 0, 0, 2, 0, 1, 0,
    5, 0, 6, 0, 1, 0, 62, 0, 0, 0, 17, 0, 1, 0, 1, 0, 0, 0, 5, 42, 183, 0, 1, 177, 0, 0, 0, 0, 0,
    1, 0, 63, 0, 6, 0, 1, 0, 62, 0, 0, 0, 102, 0, 7, 0, 4, 0, 0, 0, 90, 178, 0, 7, 18, 13, 18, 15,
    184, 0, 17, 184, 0, 23, 76, 16, 7, 61, 178, 0, 29, 43, 187, 0, 34, 89, 187, 0, 36, 89, 183, 0,
    38, 43, 182, 0, 39, 28, 6, 104, 182, 0, 43, 183, 0, 47, 184, 0, 50, 87, 178, 0, 7, 18, 13, 18,
    56, 184, 0, 17, 184, 0, 23, 78, 178, 0, 29, 45, 187, 0, 34, 89, 187, 0, 36, 89, 183, 0, 38, 45,
    182, 0, 39, 183, 0, 47, 184, 0, 50, 87, 177, 0, 0, 0, 0, 0, 1, 0, 64, 0, 0, 0, 10, 0, 1, 0, 36,
    0, 34, 0, 65, 0, 9,
];

#[cfg(test)]
pub(crate) fn probe_dir() -> std::path::PathBuf {
    std::env::var_os("FABRIC_PROBE_CLASSES")
        .filter(|dir| !dir.is_empty())
        .expect("set FABRIC_PROBE_CLASSES to the output of tools/make_fabric_probe.py")
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe_class(name: &str) -> Vec<u8> {
        std::fs::read(probe_dir().join(format!("{name}.class"))).unwrap()
    }

    fn private_member(bytes: &[u8], target: &str, field: bool) -> Vec<u8> {
        // Change only access flags in a valid javac fixture, to exercise linkage visibility.
        let mut r = Reader::new(bytes);
        r.take(8).unwrap();
        let pool = Pool::read(&mut r).unwrap();
        r.take(6).unwrap();
        let n = r.u16().unwrap();
        r.take(n as usize * 2).unwrap();
        for is_field in [true, false] {
            for _ in 0..r.u16().unwrap() {
                let offset = r.pos;
                let access = r.u16().unwrap();
                let name = pool.utf(r.u16().unwrap()).unwrap();
                r.u16().unwrap();
                if is_field == field && name == target {
                    let mut out = bytes.to_vec();
                    let private = (access & !0x0007) | 0x0002;
                    out[offset..offset + 2].copy_from_slice(&private.to_be_bytes());
                    return out;
                }
                for _ in 0..r.u16().unwrap() {
                    r.u16().unwrap();
                    let len = r.u32().unwrap() as usize;
                    r.take(len).unwrap();
                }
            }
        }
        panic!("missing fixture member {target}");
    }
    #[test]
    #[ignore]
    fn multi_class_linking_and_initialization() {
        let names = [
            "bridgeprobe/MultiProbe",
            "bridgeprobe/ModItems",
            "bridgeprobe/factory/ItemFactory",
            "bridgeprobe/factory/Keys",
        ];
        let code = names.map(probe_class);
        let inputs = names
            .iter()
            .zip(&code)
            .map(|(n, b)| (*n, b.as_slice()))
            .collect::<Vec<_>>();
        let entry = names[0];
        let namespace = "jar_multi_probe";
        let expected = vec![
            Item {
                path: "cobalt_chip".into(),
                stack: 21,
                rarity: None,
            },
            Item {
                path: "amber_chip".into(),
                stack: 64,
                rarity: None,
            },
            Item {
                path: "jade_chip".into(),
                stack: 10,
                rarity: None,
            },
            Item {
                path: "onyx_chip".into(),
                stack: 7,
                rarity: None,
            },
        ];
        assert_eq!(
            translate_classes(&inputs, entry, namespace).unwrap(),
            expected
        );
        // Split the real javac fixture at the public factory boundary.
        let split = |at, deps: &[usize], back: &[usize]| {
            translate_units(
                &[
                    ClassUnit {
                        classes: &inputs[..at],
                        dependencies: deps,
                    },
                    ClassUnit {
                        classes: &inputs[at..],
                        dependencies: back,
                    },
                ],
                entry,
                namespace,
            )
        };
        assert_eq!(split(2, &[1], &[]).unwrap(), expected);
        assert_eq!(split(2, &[1], &[0]).unwrap(), expected);
        assert_eq!(split(2, &[], &[0]), Err("undeclared class dependency"));
        assert_eq!(split(1, &[1], &[]), Err("inaccessible mod class"));
        assert_eq!(split(3, &[1], &[]), Err("inaccessible mod class"));
        for deps in [&[0][..], &[usize::MAX], &[1, 1]] {
            assert_eq!(split(2, deps, &[]), Err("invalid class delegation"));
        }
        let misplaced = [
            ClassUnit {
                classes: &inputs[2..],
                dependencies: &[1],
            },
            ClassUnit {
                classes: &inputs[..2],
                dependencies: &[],
            },
        ];
        assert_eq!(
            translate_units(&misplaced, entry, namespace),
            Err("entrypoint outside root")
        );
        // ZIP/class enumeration order must not influence JVM-style initialization order.
        let mut reversed = inputs.clone();
        reversed.reverse();
        assert_eq!(
            translate_classes(&reversed, entry, namespace).unwrap(),
            expected
        );
        assert!(translate_classes(&inputs[..3], entry, namespace).is_err());
        assert!(translate_classes(&inputs, entry, "foreign").is_err());
        let mut duplicate = inputs.clone();
        duplicate.push(inputs[1]);
        assert!(translate_classes(&duplicate, entry, namespace).is_err());
        let mut wrong = inputs.clone();
        wrong[1] = ("bridgeprobe/Wrong", inputs[1].1);
        assert!(translate_classes(&wrong, entry, namespace).is_err());
        wrong[1] = ("java/lang/ModItems", inputs[1].1);
        assert!(translate_classes(&wrong, entry, namespace).is_err());
        let empty = probe_class("bridgeprobe/EmptyUtility");
        let mut unused = inputs.clone();
        unused.push(("bridgeprobe/EmptyUtility", &empty));
        assert!(translate_classes(&unused, entry, namespace).is_err());
        assert!(
            translate_classes(&vec![inputs[0]; ARCHIVE_CLASS_LIMIT + 1], entry, namespace).is_err()
        );
        // A cross-package private method and a same-package private field must not be callable.
        let private = private_member(&code[2], "register", false);
        let mut hidden = inputs.clone();
        hidden[2] = (names[2], &private);
        assert_eq!(
            translate_classes(&hidden, entry, namespace),
            Err("inaccessible mod member")
        );
        let private = private_member(&code[1], "COBALT", true);
        hidden = inputs.clone();
        hidden[1] = (names[1], &private);
        assert_eq!(
            translate_classes(&hidden, entry, namespace),
            Err("inaccessible mod member")
        );
        let mut nonpublic = code[2].clone();
        let mut r = Reader::new(&nonpublic);
        r.take(8).unwrap();
        Pool::read(&mut r).unwrap();
        let offset = r.pos;
        let access = r.u16().unwrap() & !1;
        nonpublic[offset..offset + 2].copy_from_slice(&access.to_be_bytes());
        hidden = inputs.clone();
        hidden[2] = (names[2], &nonpublic);
        assert_eq!(
            translate_classes(&hidden, entry, namespace),
            Err("inaccessible mod class")
        );
        for group in [
            [
                "bridgeprobe/CycleRoot",
                "bridgeprobe/CycleA",
                "bridgeprobe/CycleB",
            ],
            [
                "bridgeprobe/MethodCycleRoot",
                "bridgeprobe/MethodCycleA",
                "bridgeprobe/MethodCycleB",
            ],
        ] {
            let bytes = group.map(probe_class);
            let set = group
                .iter()
                .zip(&bytes)
                .map(|(n, b)| (*n, b.as_slice()))
                .collect::<Vec<_>>();
            assert!(
                translate_classes(&set, group[0], namespace).is_err(),
                "{:?}",
                group
            );
        }
        for (idx, bytes) in code.iter().enumerate() {
            for n in 0..bytes.len() {
                let mut truncated = inputs.clone();
                truncated[idx] = (names[idx], &bytes[..n]);
                assert!(translate_classes(&truncated, entry, namespace).is_err());
            }
        }
        let mut state = 0x928d31d3u32;
        for _ in 0..25_000 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let cls = state as usize % code.len();
            let mut mutated = code[cls].clone();
            let idx = (state as usize >> 8) % mutated.len();
            mutated[idx] ^= (state >> 24) as u8;
            let mut set = inputs.clone();
            set[cls] = (names[cls], &mutated);
            let _ = translate_classes(&set, entry, namespace);
        }
    }
    #[test]
    #[ignore]
    fn helper_fields_and_rejections() {
        let good = probe_class("HelperProbe");
        assert_eq!(
            translate(&good, "bridgeprobe/HelperProbe", "jar_helper_probe").unwrap(),
            vec![
                Item {
                    path: "cobalt_chip".into(),
                    stack: 21,
                    rarity: None,
                },
                Item {
                    path: "amber_chip".into(),
                    stack: 64,
                    rarity: None,
                },
                Item {
                    path: "jade_chip".into(),
                    stack: 10,
                    rarity: None,
                },
            ]
        );
        for name in [
            "Recursive",
            "UnsupportedHelper",
            "DuplicateHelper",
            "MutableField",
            "UnusedHelper",
            "ForeignHelper",
            "BadHelperStack",
            "NoFieldInit",
            "InstanceHelper",
        ] {
            assert!(
                translate(
                    &probe_class(name),
                    &format!("bridgeprobe/{name}"),
                    "jar_helper_probe"
                )
                .is_err(),
                "{name}"
            );
        }
        for n in 0..good.len() {
            assert!(
                translate(&good[..n], "bridgeprobe/HelperProbe", "jar_helper_probe").is_err(),
                "{n}"
            );
        }
        // Deterministic mutations must not panic, including the new call/field paths.
        let mut state = 0x12345678u32;
        for _ in 0..25_000 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let mut mutated = good.clone();
            let idx = (state as usize) % mutated.len();
            mutated[idx] ^= (state >> 24) as u8;
            let _ = translate(&mutated, "bridgeprobe/HelperProbe", "jar_helper_probe");
        }
    }
    #[test]
    fn rejects_invalid_input() {
        for data in [&[][..], &[0xca, 0xfe, 0xba, 0xbe][..], &[0; 64][..]] {
            assert!(translate(data, "bridgeprobe/Probe", "jar_probe").is_err());
        }
    }
    #[test]
    fn identifier_path_limits_and_types() {
        let desc = "(Ljava/lang/String;)Lnet/minecraft/resources/Identifier;";
        let base = Value::Id("x".into());
        let suffix = |part: &str| {
            identifier_call(
                &mut vec![base.clone(), Value::Text(part.into())],
                "demo",
                "withSuffix",
                desc,
            )
        };
        assert_eq!(suffix(""), Ok(base.clone()));
        assert_eq!(
            suffix(&"a".repeat(127)),
            Ok(Value::Id(format!("x{}", "a".repeat(127))))
        );
        for part in [
            "//",
            "/.",
            "/..",
            ":x",
            "A",
            &"a".repeat(128),
            &"a".repeat(129),
        ] {
            assert_eq!(suffix(part), Err("invalid derived item path"));
        }
        assert_eq!(
            identifier_call(
                &mut vec![Value::Key("x".into())],
                "demo",
                "getPath",
                "()Ljava/lang/String;"
            ),
            Err("expected identifier receiver")
        );
        assert_eq!(
            identifier_call(&mut vec![base, Value::Int(1)], "demo", "withPath", desc),
            Err("expected identifier path string")
        );
    }

    #[test]
    #[ignore]
    fn explicit_rarity_and_registration_order() {
        let evaluate = |name: &str| {
            let bytes = probe_class(name);
            translate(&bytes, &format!("bridgeprobe/{name}"), "jar_rarity")
        };
        let expected = |rarity| {
            vec![Item {
                path: "shard".into(),
                stack: 16,
                rarity,
            }]
        };
        for (name, rarity) in [
            ("Control", None),
            ("Common", Some("common")),
            ("Uncommon", Some("uncommon")),
            ("Rare", Some("rare")),
            ("Epic", Some("epic")),
        ] {
            assert_eq!(evaluate(name), Ok(expected(rarity)), "{name}");
        }
        assert_eq!(
            evaluate("RarityDefaultStack"),
            Ok(vec![Item {
                path: "shard".into(),
                stack: 64,
                rarity: Some("uncommon"),
            }])
        );
        for index in 0..6 {
            let name = format!("RarityOrder{index}");
            assert_eq!(evaluate(&name), Ok(expected(Some("uncommon"))), "{name}");
        }
        for (name, reason) in [
            ("Twice", "duplicate item rarity"),
            ("InvalidSecond", "duplicate item rarity"),
            ("BadRarityName", "unsupported rarity constant"),
            ("BadRarityOwner", "invalid rarity field"),
            ("BadRarityType", "invalid rarity field"),
            ("BadRarityOverload", "unsupported rarity signature"),
            ("RarityMissingKey", "missing item key"),
            ("RarityBadStack", "stack size out of range"),
        ] {
            assert_eq!(evaluate(name), Err(reason), "{name}");
        }
    }

    #[test]
    #[ignore]
    fn derived_item_identifiers() {
        let evaluate = |name: &str| {
            let bytes = probe_class(name);
            translate(&bytes, &format!("bridgeprobe/{name}"), "jar_ids")
        };
        let items = evaluate("DerivedProbe").unwrap();
        assert_eq!(
            items
                .iter()
                .map(|i| (i.path.as_str(), i.stack))
                .collect::<Vec<_>>(),
            [("cobalt_chip", 13), ("amber_chip", 29), ("jade_chip", 47)]
        );
        for (name, reason) in [
            ("WrongId", "item registration ID mismatch"),
            (
                "WrongOverload",
                "unsupported Identifier method or descriptor",
            ),
            ("ForeignId", "foreign or invalid item path"),
            ("MutableId", "unsupported mod field"),
            ("WrongKey", "unsupported ResourceKey field signature"),
            ("MutableKey", "unsupported mod field"),
            ("DuplicateId", "duplicate or too many items"),
            ("BadPrefix", "invalid derived item path"),
            ("BadSuffix", "invalid derived item path"),
            ("BadPath", "invalid derived item path"),
            ("OversizeId", "invalid derived item path"),
        ] {
            assert_eq!(evaluate(name), Err(reason), "{name}");
        }
    }
    #[test]
    fn qualified_identifiers() {
        // Adapt both registrations in the javac fixture without shifting code offsets.
        let evaluate = |id: &str| {
            let mut bytes = PROBE_CLASS.to_vec();
            for (old, new) in [
                ("fromNamespaceAndPath", "parse"),
                (
                    "(Ljava/lang/String;Ljava/lang/String;)Lnet/minecraft/resources/Identifier;",
                    "(Ljava/lang/String;)Lnet/minecraft/resources/Identifier;",
                ),
                ("cobalt_chip", id),
                ("amber_chip", "jar_probe:amber_chip"),
            ] {
                let at = bytes
                    .windows(old.len())
                    .position(|w| w == old.as_bytes())
                    .unwrap();
                bytes[at - 2..at].copy_from_slice(&(new.len() as u16).to_be_bytes());
                bytes.splice(at..at + old.len(), new.bytes());
            }
            for path in [15, 56] {
                let at = bytes
                    .windows(7)
                    .position(|w| w == [18, 13, 18, path, 184, 0, 17])
                    .unwrap();
                bytes[at..at + 2].fill(0); // nop out the separate namespace argument
            }
            translate(&bytes, "bridgeprobe/Probe", "jar_probe")
        };
        assert_eq!(
            evaluate("jar_probe:cobalt_chip"),
            translate(PROBE_CLASS, "bridgeprobe/Probe", "jar_probe")
        );
        assert_eq!(
            evaluate("jar_probe:parts/cobalt").unwrap()[0].path,
            "parts/cobalt"
        );
        for id in [
            "cobalt",
            ":cobalt",
            "foreign:cobalt",
            "jar_probe:",
            "jar_probe:../x",
            "jar_probe:a:b",
            "jar_probe:Upper",
            "jar_probe:amber_chip",
        ] {
            assert!(evaluate(id).is_err(), "{id}");
        }
    }

    #[test]
    fn local_increments() {
        let at = PROBE_CLASS
            .windows(4)
            .position(|w| w == [28, 6, 104, 182])
            .unwrap();
        let evaluate = |index, delta: i8| {
            let mut bytes = PROBE_CLASS.to_vec();
            // Replace iload_2, iconst_3, imul with iinc, iload_2.
            bytes.splice(at..at + 3, [0x84, index, delta as u8, 28]);
            let header = bytes
                .windows(9)
                .position(|w| w == [102, 0, 7, 0, 4, 0, 0, 0, 90])
                .unwrap();
            bytes[header] += 1;
            bytes[header + 8] += 1;
            translate(&bytes, "bridgeprobe/Probe", "jar_probe").map(|items| items[0].stack)
        };
        assert_eq!(evaluate(2, -6), Ok(1));
        assert_eq!(evaluate(2, 92), Ok(99));
        for delta in [-7, 93] {
            assert_eq!(evaluate(2, delta), Err("stack size out of range"));
        }
        for index in [0, 1, 3, 4, 255] {
            assert_eq!(evaluate(index, 1), Err("expected initialized int local"));
        }
    }

    #[test]
    fn integer_stack_expressions() {
        // Replace the fixture's iload_2, iconst_3, imul without changing code length.
        let at = PROBE_CLASS
            .windows(4)
            .position(|w| w == [28, 6, 104, 182])
            .unwrap();
        let evaluate = |rhs, op| {
            let mut bytes = PROBE_CLASS.to_vec();
            bytes[at + 1] = rhs;
            bytes[at + 2] = op;
            translate(&bytes, "bridgeprobe/Probe", "jar_probe").map(|items| items[0].stack)
        };
        for (op, expected) in [
            (0x6c, 2),
            (0x70, 1),
            (0x78, 56),
            (0x7e, 3),
            (0x80, 7),
            (0x82, 4),
        ] {
            assert_eq!(evaluate(6, op), Ok(expected));
        }
        for op in [0x7a, 0x7c] {
            assert_eq!(evaluate(4, op), Ok(3));
        }
        for op in [0x6c, 0x70] {
            assert_eq!(evaluate(3, op), Err("division by zero"));
        }
        assert!(evaluate(8, 0x78).is_err()); // 224 exceeds stacksTo's limit.
    }

    #[test]
    #[ignore]
    fn rejects_invalid_generated_classes() {
        for name in [
            "Foreign",
            "BadStack",
            "Unsupported",
            "Duplicate",
            "Constructor",
            "Fields",
        ] {
            let bytes = probe_class(name);
            assert!(
                translate(&bytes, &format!("bridgeprobe/{name}"), "jar_probe").is_err(),
                "{name}"
            );
        }
    }

    #[test]
    fn rejects_ambiguous_ownership_and_invalid_plans() {
        let entry = "bridgeprobe/Probe";
        let classes = [(entry, PROBE_CLASS)];
        let run = |units: &[ClassUnit<'_>]| translate_units(units, entry, "jar_probe");
        let unit = |dependencies: &'static [usize]| ClassUnit {
            classes: &classes,
            dependencies,
        };
        assert_eq!(run(&[]), Err("archive class limit"));
        assert_eq!(run(&[unit(&[1]), unit(&[])]), Err("duplicate mod class"));
        assert_eq!(
            run(&[unit(&[1, 1]), unit(&[]), unit(&[])]),
            Err("invalid class delegation")
        );
        assert_eq!(
            run(&[unit(&[usize::MAX]), unit(&[])]),
            Err("invalid class delegation")
        );
        let full = [(entry, PROBE_CLASS); ARCHIVE_CLASS_LIMIT];
        assert_eq!(
            run(&[
                unit(&[]),
                ClassUnit {
                    classes: &full,
                    dependencies: &[]
                }
            ]),
            Err("archive class limit")
        );
    }

    #[test]
    fn translated_fixture_and_negative_cases() {
        let good = PROBE_CLASS;
        assert_eq!(
            translate(good, "bridgeprobe/Probe", "jar_probe").unwrap(),
            vec![
                Item {
                    path: "cobalt_chip".into(),
                    stack: 21,
                    rarity: None,
                },
                Item {
                    path: "amber_chip".into(),
                    stack: 64,
                    rarity: None,
                }
            ]
        );
        assert!(translate(good, "bridgeprobe/Other", "jar_probe").is_err());
        assert!(translate(good, "bridgeprobe/Probe", "foreign").is_err());
        for n in 0..good.len() {
            assert!(
                translate(&good[..n], "bridgeprobe/Probe", "jar_probe").is_err(),
                "{n}"
            );
        }
    }
}
