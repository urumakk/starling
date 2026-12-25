//! Bounded, opt-in recognition of straight-line Fabric item registrations and same-class helpers.
//! No JVM, reflection, native code, or arbitrary method execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub path: String,
    pub stack: u8,
}
type Result<T> = std::result::Result<T, &'static str>;
const LIMIT: usize = 1_048_576;
const OBJECT: &str = "java/lang/Object";
const MOD: &str = "net/fabricmc/api/ModInitializer";
const ID: &str = "net/minecraft/resources/Identifier";
const KEY: &str = "net/minecraft/resources/ResourceKey";
const ITEM: &str = "net/minecraft/world/item/Item";
const PROPS: &str = "net/minecraft/world/item/Item$Properties";
const REG: &str = "net/minecraft/core/Registry";
const BUILTIN: &str = "net/minecraft/core/registries/BuiltInRegistries";
const REGISTRIES: &str = "net/minecraft/core/registries/Registries";

struct Reader<'a> { data: &'a [u8], pos: usize }
impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self { Self { data, pos: 0 } }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or("size overflow")?;
        let out = self.data.get(self.pos..end).ok_or("truncated class")?;
        self.pos = end; Ok(out)
    }
    fn u8(&mut self) -> Result<u8> { Ok(self.take(1)?[0]) }
    fn u16(&mut self) -> Result<u16> { Ok(u16::from_be_bytes(self.take(2)?.try_into().map_err(|_| "u16")?)) }
    fn u32(&mut self) -> Result<u32> { Ok(u32::from_be_bytes(self.take(4)?.try_into().map_err(|_| "u32")?)) }
    fn done(&self) -> bool { self.pos == self.data.len() }
}
#[derive(Clone, Debug)]
enum Cp { None, Utf(String), Int(i32), Class(u16), Str(u16), Nt(u16,u16), Member(u8,u16,u16) }
struct Pool(Vec<Cp>);
impl Pool {
    fn read(r: &mut Reader<'_>) -> Result<Self> {
        let n = r.u16()? as usize;
        if n == 0 || n > 8192 { return Err("constant pool limit"); }
        let mut cp = vec![Cp::None];
        while cp.len() < n {
            let tag = r.u8()?;
            let value = match tag {
                1 => { let n=r.u16()? as usize; Cp::Utf(std::str::from_utf8(r.take(n)?).map_err(|_| "non-UTF8 constant")?.to_owned()) },
                3 => Cp::Int(r.u32()? as i32),
                7 => Cp::Class(r.u16()?),
                8 => Cp::Str(r.u16()?),
                9..=11 => Cp::Member(tag,r.u16()?,r.u16()?),
                12 => Cp::Nt(r.u16()?,r.u16()?),
                // Reject unsupported constants instead of ignoring possible behavior.
                _ => return Err("unsupported constant tag"),
            };
            cp.push(value);
        }
        Ok(Self(cp))
    }
    fn at(&self,n:u16)->Result<&Cp>{self.0.get(n as usize).ok_or("invalid constant index")}
    fn utf(&self,n:u16)->Result<&str>{match self.at(n)?{Cp::Utf(s)=>Ok(s),_=>Err("expected string")}}
    fn class(&self,n:u16)->Result<&str>{match self.at(n)?{Cp::Class(s)=>self.utf(*s),_=>Err("expected class")}}
    fn member(&self,n:u16,tag:u8)->Result<(&str,&str,&str)>{
        match self.at(n)? {
            Cp::Member(t,c,nt) if *t==tag => match self.at(*nt)? {
                Cp::Nt(name,desc)=>Ok((self.class(*c)?,self.utf(*name)?,self.utf(*desc)?)),
                _=>Err("expected name/type")
            }, _=>Err("unexpected member reference")
        }
    }
    fn constant(&self,n:u16)->Result<Value>{
        match self.at(n)?{Cp::Int(v)=>Ok(Value::Int(*v)),Cp::Str(s)=>Ok(Value::Text(self.utf(*s)?.into())),_=>Err("unsupported literal")}
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum Value {
    This, Int(i32), Text(String), ItemRegistryKey, ItemRegistry, Id(String), Key(String),
    NewProps, NewItem, Properties(Option<String>, u8), Item(String,u8), Registered,
}
fn pop(s:&mut Vec<Value>)->Result<Value>{s.pop().ok_or("operand stack underflow")}
fn expect(s:&mut Vec<Value>,v:Value)->Result<()>{if pop(s)?==v{Ok(())}else{Err("unexpected operand")}}
fn path_ok(path:&str)->bool{
    !path.is_empty() && path.len()<=128 &&
    path.split('/').all(|p| !p.is_empty() && p.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_-".contains(&b)))
}
fn code<'a>(r:&mut Reader<'a>,p:&Pool)->Result<(&'a [u8],usize,usize)>{
    let mut found=None;
    let mut signature=false;
    let count=r.u16()?;
    for _ in 0..count{
        let name=p.utf(r.u16()?)?;
        let n=r.u32()? as usize;
        let data=r.take(n)?;
        if name=="Signature" && !signature {
            // Generic type metadata has no execution semantics. Validate its structure.
            let mut attr=Reader::new(data);
            p.utf(attr.u16()?)?;
            if !attr.done(){return Err("invalid Signature attribute")}
            signature=true;
            continue;
        }
        if name!="Code" || found.is_some(){return Err("unsupported method attribute")}
        let mut c=Reader::new(data);
        let stack=c.u16()? as usize; let locals=c.u16()? as usize;
        let n=c.u32()? as usize;
        if stack>128 || locals>128 || n>16384 || n==0{return Err("method limit")}
        let bytes=c.take(n)?;
        if c.u16()?!=0{return Err("exception handlers unsupported")}
        for _ in 0..c.u16()?{
            let attr=p.utf(c.u16()?)?;
            if !matches!(attr,"LineNumberTable"|"LocalVariableTable"|"LocalVariableTypeTable"){return Err("unsupported Code attribute")}
            let len=c.u32()? as usize;c.take(len)?;
        }
        if !c.done(){return Err("invalid Code attribute")}
        found=Some((bytes,stack,locals));
    }
    found.ok_or("missing Code")
}
// Static helper signatures deliberately exclude arrays, arbitrary objects and mutable properties.
#[derive(Clone, Copy)]
enum Kind { Int, Text, Item, Key, Id }
impl Kind {
    fn accepts(self,v:&Value)->bool {
        matches!((self,v),(Self::Int,Value::Int(_))|(Self::Text,Value::Text(_))|
            (Self::Item,Value::Registered)|(Self::Key,Value::Key(_))|(Self::Id,Value::Id(_)))
    }
}
fn signature(desc:&str)->Result<(Vec<Kind>,Option<Kind>)>{
    let (params,ret)=desc.strip_prefix('(').and_then(|s|s.split_once(')')).ok_or("invalid signature")?;
    let mut params=params; let mut kinds=Vec::new();
    while !params.is_empty(){
        if kinds.len()>=4{return Err("helper parameter limit")}
        if let Some(t)=params.strip_prefix('I'){kinds.push(Kind::Int);params=t;}
        else if let Some(t)=params.strip_prefix("Ljava/lang/String;"){kinds.push(Kind::Text);params=t;}
        else if let Some(t)=params.strip_prefix("Lnet/minecraft/resources/ResourceKey;"){kinds.push(Kind::Key);params=t;}
        else if let Some(t)=params.strip_prefix("Lnet/minecraft/resources/Identifier;"){kinds.push(Kind::Id);params=t;}
        else{return Err("unsupported helper parameter")}
    }
    let ret=match ret{
        "V"=>None,"I"=>Some(Kind::Int),"Ljava/lang/String;"=>Some(Kind::Text),
        "Lnet/minecraft/world/item/Item;"=>Some(Kind::Item),
        "Lnet/minecraft/resources/ResourceKey;"=>Some(Kind::Key),
        "Lnet/minecraft/resources/Identifier;"=>Some(Kind::Id),
        _=>return Err("unsupported helper return")
    };
    Ok((kinds,ret))
}
#[derive(Clone, Copy)]
struct Method<'a>{name:&'a str,desc:&'a str,bytes:&'a [u8],stack:usize,locals:usize}
struct Vm<'a>{
    p:&'a Pool,class:&'a str,namespace:&'a str,helpers:Vec<Method<'a>>,
    fields:Vec<(&'a str,Option<Value>)>,items:Vec<Item>,used:Vec<bool>,budget:usize,
}
impl<'a> Vm<'a>{
fn run(&mut self,method:Method<'a>,args:Vec<Value>,depth:usize)->Result<Option<Value>>{
    if depth>=8{return Err("helper call depth")}
    let p=self.p;
    let (types,ret)=signature(method.desc)?;
    if method.name=="onInitialize" {
        if !args.is_empty()||!types.is_empty(){return Err("initializer arguments")}
    }else if args.len()!=types.len() || !args.iter().zip(types).all(|(v,t)|t.accepts(v)){
        return Err("invalid helper arguments")
    }
    let mut r=Reader::new(method.bytes);
    let mut s=Vec::new();
    let mut local=vec![None;method.locals];
    if method.name=="onInitialize" {
        *local.get_mut(0).ok_or("missing this")?=Some(Value::This);
    } else {
        for (idx,arg) in args.into_iter().enumerate(){
            *local.get_mut(idx).ok_or("missing parameter local")?=Some(arg);
        }
    }
    while !r.done(){
        self.budget=self.budget.checked_sub(1).ok_or("instruction budget")?;
        let op=r.u8()?;
        match op {
            0x02..=0x08=>s.push(Value::Int(op as i32-3)),
            0x10=>s.push(Value::Int(r.u8()? as i8 as i32)),
            0x11=>s.push(Value::Int(r.u16()? as i16 as i32)),
            0x12|0x13=>{let n=if op==0x12{r.u8()? as u16}else{r.u16()?};s.push(p.constant(n)?);}
            0x15|0x19|0x1a..=0x1d|0x2a..=0x2d=>{
                let i=match op{0x15|0x19=>r.u8()? as usize,0x1a..=0x1d=>(op-0x1a) as usize,_=>(op-0x2a) as usize};
                let v=local.get(i).and_then(Option::as_ref).ok_or("unset local")?;
                let integer=op==0x15||(0x1a..=0x1d).contains(&op);
                if integer!=matches!(v,Value::Int(_)){return Err("local type mismatch")}
                s.push(v.clone());
            }
            0x36|0x3a|0x3b..=0x3e|0x4b..=0x4e=>{
                let i=match op{0x36|0x3a=>r.u8()? as usize,0x3b..=0x3e=>(op-0x3b) as usize,_=>(op-0x4b) as usize};
                let v=pop(&mut s)?;
                let integer=op==0x36||(0x3b..=0x3e).contains(&op);
                if (i==0 && method.name=="onInitialize")||integer!=matches!(v,Value::Int(_))||!matches!(v,Value::Int(_)|Value::Text(_)|Value::Id(_)|Value::Key(_)|Value::ItemRegistry|Value::ItemRegistryKey|Value::Registered){return Err("mutable or unsupported local")}
                *local.get_mut(i).ok_or("invalid local")?=Some(v);
            }
            0x57=>expect(&mut s,Value::Registered)?,
            0x59=>{let v=s.last().ok_or("empty dup")?;if !matches!(v,Value::NewProps|Value::NewItem){return Err("unsupported dup")}s.push(v.clone());}
            0x60|0x64|0x68=>{
                let Value::Int(b)=pop(&mut s)? else{return Err("expected int")};
                let Value::Int(a)=pop(&mut s)? else{return Err("expected int")};
                s.push(Value::Int(match op{0x60=>a.wrapping_add(b),0x64=>a.wrapping_sub(b),_=>a.wrapping_mul(b)}));
            }
            0xb2=>match p.member(r.u16()?,9)?{
                (REGISTRIES,"ITEM","Lnet/minecraft/resources/ResourceKey;")=>s.push(Value::ItemRegistryKey),
                (BUILTIN,"ITEM","Lnet/minecraft/core/DefaultedRegistry;"|"Lnet/minecraft/core/Registry;")=>s.push(Value::ItemRegistry),
                (owner,name,"Lnet/minecraft/world/item/Item;") if owner==self.class=>{
                    let value=self.fields.iter().find(|(n,_)|*n==name)
                        .and_then(|(_,v)|v.clone()).ok_or("uninitialized item field")?;
                    s.push(value);
                }
                _=>return Err("unsupported field")
            },
            0xb3=>{
                let (owner,name,desc)=p.member(r.u16()?,9)?;
                if owner!=self.class || desc!="Lnet/minecraft/world/item/Item;" || method.name!="<clinit>" {
                    return Err("unsupported field store")
                }
                expect(&mut s,Value::Registered)?;
                let (_,v)=self.fields.iter_mut().find(|(n,_)|*n==name).ok_or("unknown item field")?;
                if v.replace(Value::Registered).is_some(){return Err("duplicate item field assignment")}
            },
            0xbb=>match p.class(r.u16()?)?{PROPS=>s.push(Value::NewProps),ITEM=>s.push(Value::NewItem),_=>return Err("unsupported allocation")},
            0xb7=>match p.member(r.u16()?,10)?{
                (PROPS,"<init>","()V")=>{expect(&mut s,Value::NewProps)?;expect(&mut s,Value::NewProps)?;s.push(Value::Properties(None,64));}
                (ITEM,"<init>","(Lnet/minecraft/world/item/Item$Properties;)V")=>{
                    let Value::Properties(Some(key),stack)=pop(&mut s)? else{return Err("missing item key")};
                    expect(&mut s,Value::NewItem)?;expect(&mut s,Value::NewItem)?;s.push(Value::Item(key,stack));
                }
                _=>return Err("unsupported constructor")
            },
            0xb6=>match p.member(r.u16()?,10)?{
                (PROPS,"setId","(Lnet/minecraft/resources/ResourceKey;)Lnet/minecraft/world/item/Item$Properties;")=>{
                    let Value::Key(key)=pop(&mut s)? else{return Err("missing key")};
                    let Value::Properties(None,stack)=pop(&mut s)? else{return Err("duplicate/invalid setId")};
                    s.push(Value::Properties(Some(key),stack));
                }
                (PROPS,"stacksTo","(I)Lnet/minecraft/world/item/Item$Properties;")=>{
                    let Value::Int(n)=pop(&mut s)? else{return Err("expected stack size")};
                    if !(1..=99).contains(&n){return Err("stack size out of range")}
                    let Value::Properties(key,_)=pop(&mut s)? else{return Err("expected item properties")};
                    s.push(Value::Properties(key,n as u8));
                }
                _=>return Err("unsupported virtual call")
            },
            0xb8=>{
                let n=r.u16()?;
                // Registry is an interface, its static call has an InterfaceMethodref.
                let member=p.member(n,10).or_else(|_|p.member(n,11))?;
                match member {
                    (ID,"fromNamespaceAndPath","(Ljava/lang/String;Ljava/lang/String;)Lnet/minecraft/resources/Identifier;")=>{
                        let Value::Text(path)=pop(&mut s)? else{return Err("expected path")};
                        let Value::Text(ns)=pop(&mut s)? else{return Err("expected namespace")};
                        if ns!=self.namespace||!path_ok(&path){return Err("foreign or invalid item path")}
                        s.push(Value::Id(path));
                    }
                    (KEY,"create","(Lnet/minecraft/resources/ResourceKey;Lnet/minecraft/resources/Identifier;)Lnet/minecraft/resources/ResourceKey;")=>{
                        let Value::Id(path)=pop(&mut s)? else{return Err("expected identifier")};
                        expect(&mut s,Value::ItemRegistryKey)?;s.push(Value::Key(path));
                    }
                    (REG,"register","(Lnet/minecraft/core/Registry;Lnet/minecraft/resources/ResourceKey;Ljava/lang/Object;)Ljava/lang/Object;")=>{
                        let Value::Item(path,stack)=pop(&mut s)? else{return Err("expected plain item")};
                        expect(&mut s,Value::Key(path.clone()))?;expect(&mut s,Value::ItemRegistry)?;
                        if self.items.len()>=64||self.items.iter().any(|i|i.path==path){return Err("duplicate or too many items")}
                        self.items.push(Item{path,stack});s.push(Value::Registered);
                    }
                    (owner,name,desc) if owner==self.class && p.member(n,10).is_ok()=>{
                        let idx=self.helpers.iter().position(|m|m.name==name&&m.desc==desc)
                            .ok_or("unsupported same-class call")?;
                        let callee=self.helpers[idx];
                        let (kinds,_)=signature(desc)?;
                        let mut args=Vec::with_capacity(kinds.len());
                        for kind in kinds.iter().rev(){
                            let arg=pop(&mut s)?;
                            if !kind.accepts(&arg){return Err("helper argument type")}
                            args.push(arg);
                        }
                        args.reverse();
                        self.used[idx]=true;
                        if let Some(value)=self.run(callee,args,depth+1)?{s.push(value);}
                    }
                    _=>return Err("unsupported static call")
                }
            }
            0xc0=>{
                if p.class(r.u16()?)?!=ITEM{return Err("unsupported checkcast")}
                expect(&mut s,Value::Registered)?;s.push(Value::Registered);
            }
            0xac|0xb0|0xb1=>{
                if !r.done(){return Err("trailing code after return")}
                let result=match (op,ret){
                    (0xb1,None)=>None,
                    (0xac,Some(Kind::Int))=>Some(pop(&mut s)?),
                    (0xb0,Some(Kind::Item|Kind::Key|Kind::Id|Kind::Text))=>Some(pop(&mut s)?),
                    _=>return Err("invalid return type")
                };
                if !s.is_empty() || result.as_ref().is_some_and(|x|!ret.is_some_and(|k|k.accepts(x))) {
                    return Err("invalid return stack")
                }
                return Ok(result)
            }
            _=>return Err("unsupported instruction")
        }
        if s.len()>method.stack{return Err("operand stack limit")}
    }
    Err("missing return")
}
}
/// Recognize one initializer, optional same-class helpers and final registered item fields.
pub fn translate(bytes:&[u8],class:&str,namespace:&str)->Result<Vec<Item>>{
    if bytes.len()>LIMIT{return Err("class too large")}
    let mut r=Reader::new(bytes);
    if r.u32()?!=0xcafebabe||r.u16()?!=0||!(52..=70).contains(&r.u16()?){return Err("unsupported class version")}
    let p=Pool::read(&mut r)?;
    let flags=r.u16()?;
    if flags & !0x0031 !=0||flags&1==0||p.class(r.u16()?)?!=class||p.class(r.u16()?)?!=OBJECT{return Err("unsupported initializer class")}
    if r.u16()?!=1||p.class(r.u16()?)?!=MOD{return Err("unsupported interfaces")}
    let field_count=r.u16()?;
    if field_count>64{return Err("field limit")}
    let mut fields=Vec::new();
    for _ in 0..field_count{
        let access=r.u16()?;
        let name=p.utf(r.u16()?)?;
        let desc=p.utf(r.u16()?)?;
        // Only static final plain Item fields; no arbitrary field types, attributes or writes.
        if !matches!(access,0x0018|0x0019|0x001a|0x001c) || name.is_empty() ||
            desc!="Lnet/minecraft/world/item/Item;" || r.u16()?!=0 ||
            fields.iter().any(|(n,_)|*n==name){return Err("unsupported item field")}
        fields.push((name,None));
    }
    let method_count=r.u16()?;
    if !(2..=19).contains(&method_count){return Err("method count limit")}
    let mut ctor=false;let mut main=None;let mut clinit=None;let mut helpers:Vec<Method<'_>>=Vec::new();
    for _ in 0..method_count{
        let access=r.u16()?;
        let name=p.utf(r.u16()?)?;
        let desc=p.utf(r.u16()?)?;
        let (bytes,stack,locals)=code(&mut r,&p)?;
        let method=Method{name,desc,bytes,stack,locals};
        match name {
            "<init>" if !ctor&&access==1&&desc=="()V"=>{
                let mut c=Reader::new(bytes);
                if c.u8()?!=0x2a||c.u8()?!=0xb7||p.member(c.u16()?,10)?!=(OBJECT,"<init>","()V")||c.u8()?!=0xb1||!c.done()||stack<1||locals<1{return Err("nontrivial constructor")}
                ctor=true;
            }
            "onInitialize" if main.is_none()&&access==1&&desc=="()V"=>main=Some(method),
            "<clinit>" if clinit.is_none()&&access==0x0008&&desc=="()V"=>clinit=Some(method),
            name if !name.is_empty()&&!name.starts_with('<')&&name!="onInitialize"&&matches!(access,0x0008|0x0009|0x000a|0x000c)=>{
                signature(desc)?;
                if helpers.len()>=16||helpers.iter().any(|m|m.name==name && m.desc==desc){return Err("duplicate or too many helpers")}
                helpers.push(method);
            }
            _=>return Err("unsupported method")
        }
    }
    for _ in 0..r.u16()?{
        let attr=p.utf(r.u16()?)?;
        let n=r.u32()? as usize;
        let mut info=Reader::new(r.take(n)?);
        match attr {
            "SourceFile"=>{p.utf(info.u16()?)?;}
            "InnerClasses"=>{
                for _ in 0..info.u16()?{
                    p.class(info.u16()?)?;
                    let outer=info.u16()?;if outer!=0{p.class(outer)?;}
                    let name=info.u16()?;if name!=0{p.utf(name)?;}
                    info.u16()?;
                }
            }
            _=>return Err("unsupported class attribute")
        }
        if !info.done(){return Err("invalid class attribute")}
    }
    if !ctor||!r.done(){return Err("invalid class structure")}
    let main=main.ok_or("no initializer")?;
    let used=vec![false;helpers.len()];
    let mut vm=Vm{p:&p,class,namespace,helpers,fields,items:Vec::new(),used,budget:32_768};
    if let Some(m)=clinit{vm.run(m,Vec::new(),0)?;}
    if vm.fields.iter().any(|(_,v)|v.is_none()){return Err("uninitialized item field")}
    vm.run(main,Vec::new(),0)?;
    if vm.items.is_empty()||vm.used.iter().any(|v|!*v){return Err("no registrations or unused helper")}
    Ok(vm.items)
}


#[cfg(test)]
pub(crate) const PROBE_CLASS: &[u8] = &[
    202, 254, 186, 190, 0, 0, 0, 65, 0, 66, 10, 0, 2, 0, 3, 7, 0, 4, 12, 0, 5, 0, 6, 1,
    0, 16, 106, 97, 118, 97, 47, 108, 97, 110, 103, 47, 79, 98, 106, 101, 99, 116, 1, 0, 6, 60, 105, 110,
    105, 116, 62, 1, 0, 3, 40, 41, 86, 9, 0, 8, 0, 9, 7, 0, 10, 12, 0, 11, 0, 12, 1, 0,
    40, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 99, 111, 114, 101, 47, 114, 101, 103, 105,
    115, 116, 114, 105, 101, 115, 47, 82, 101, 103, 105, 115, 116, 114, 105, 101, 115, 1, 0, 4, 73, 84, 69, 77,
    1, 0, 37, 76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 114, 101, 115, 111, 117, 114,
    99, 101, 115, 47, 82, 101, 115, 111, 117, 114, 99, 101, 75, 101, 121, 59, 8, 0, 14, 1, 0, 9, 106, 97,
    114, 95, 112, 114, 111, 98, 101, 8, 0, 16, 1, 0, 11, 99, 111, 98, 97, 108, 116, 95, 99, 104, 105, 112,
    10, 0, 18, 0, 19, 7, 0, 20, 12, 0, 21, 0, 22, 1, 0, 34, 110, 101, 116, 47, 109, 105, 110, 101,
    99, 114, 97, 102, 116, 47, 114, 101, 115, 111, 117, 114, 99, 101, 115, 47, 73, 100, 101, 110, 116, 105, 102, 105,
    101, 114, 1, 0, 20, 102, 114, 111, 109, 78, 97, 109, 101, 115, 112, 97, 99, 101, 65, 110, 100, 80, 97, 116,
    104, 1, 0, 74, 40, 76, 106, 97, 118, 97, 47, 108, 97, 110, 103, 47, 83, 116, 114, 105, 110, 103, 59, 76,
    106, 97, 118, 97, 47, 108, 97, 110, 103, 47, 83, 116, 114, 105, 110, 103, 59, 41, 76, 110, 101, 116, 47, 109,
    105, 110, 101, 99, 114, 97, 102, 116, 47, 114, 101, 115, 111, 117, 114, 99, 101, 115, 47, 73, 100, 101, 110, 116,
    105, 102, 105, 101, 114, 59, 10, 0, 24, 0, 25, 7, 0, 26, 12, 0, 27, 0, 28, 1, 0, 35, 110, 101,
    116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 114, 101, 115, 111, 117, 114, 99, 101, 115, 47, 82, 101,
    115, 111, 117, 114, 99, 101, 75, 101, 121, 1, 0, 6, 99, 114, 101, 97, 116, 101, 1, 0, 112, 40, 76, 110,
    101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 114, 101, 115, 111, 117, 114, 99, 101, 115, 47, 82,
    101, 115, 111, 117, 114, 99, 101, 75, 101, 121, 59, 76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102,
    116, 47, 114, 101, 115, 111, 117, 114, 99, 101, 115, 47, 73, 100, 101, 110, 116, 105, 102, 105, 101, 114, 59, 41,
    76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 114, 101, 115, 111, 117, 114, 99, 101, 115,
    47, 82, 101, 115, 111, 117, 114, 99, 101, 75, 101, 121, 59, 9, 0, 30, 0, 31, 7, 0, 32, 12, 0, 11,
    0, 33, 1, 0, 47, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 99, 111, 114, 101, 47,
    114, 101, 103, 105, 115, 116, 114, 105, 101, 115, 47, 66, 117, 105, 108, 116, 73, 110, 82, 101, 103, 105, 115, 116,
    114, 105, 101, 115, 1, 0, 38, 76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 99, 111,
    114, 101, 47, 68, 101, 102, 97, 117, 108, 116, 101, 100, 82, 101, 103, 105, 115, 116, 114, 121, 59, 7, 0, 35,
    1, 0, 29, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 119, 111, 114, 108, 100, 47, 105,
    116, 101, 109, 47, 73, 116, 101, 109, 7, 0, 37, 1, 0, 40, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114,
    97, 102, 116, 47, 119, 111, 114, 108, 100, 47, 105, 116, 101, 109, 47, 73, 116, 101, 109, 36, 80, 114, 111, 112,
    101, 114, 116, 105, 101, 115, 10, 0, 36, 0, 3, 10, 0, 36, 0, 40, 12, 0, 41, 0, 42, 1, 0, 5,
    115, 101, 116, 73, 100, 1, 0, 81, 40, 76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47,
    114, 101, 115, 111, 117, 114, 99, 101, 115, 47, 82, 101, 115, 111, 117, 114, 99, 101, 75, 101, 121, 59, 41, 76,
    110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 119, 111, 114, 108, 100, 47, 105, 116, 101, 109,
    47, 73, 116, 101, 109, 36, 80, 114, 111, 112, 101, 114, 116, 105, 101, 115, 59, 10, 0, 36, 0, 44, 12, 0,
    45, 0, 46, 1, 0, 8, 115, 116, 97, 99, 107, 115, 84, 111, 1, 0, 45, 40, 73, 41, 76, 110, 101, 116,
    47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 119, 111, 114, 108, 100, 47, 105, 116, 101, 109, 47, 73, 116,
    101, 109, 36, 80, 114, 111, 112, 101, 114, 116, 105, 101, 115, 59, 10, 0, 34, 0, 48, 12, 0, 5, 0, 49,
    1, 0, 45, 40, 76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116, 47, 119, 111, 114, 108, 100,
    47, 105, 116, 101, 109, 47, 73, 116, 101, 109, 36, 80, 114, 111, 112, 101, 114, 116, 105, 101, 115, 59, 41, 86,
    11, 0, 51, 0, 52, 7, 0, 53, 12, 0, 54, 0, 55, 1, 0, 27, 110, 101, 116, 47, 109, 105, 110, 101,
    99, 114, 97, 102, 116, 47, 99, 111, 114, 101, 47, 82, 101, 103, 105, 115, 116, 114, 121, 1, 0, 8, 114, 101,
    103, 105, 115, 116, 101, 114, 1, 0, 104, 40, 76, 110, 101, 116, 47, 109, 105, 110, 101, 99, 114, 97, 102, 116,
    47, 99, 111, 114, 101, 47, 82, 101, 103, 105, 115, 116, 114, 121, 59, 76, 110, 101, 116, 47, 109, 105, 110, 101,
    99, 114, 97, 102, 116, 47, 114, 101, 115, 111, 117, 114, 99, 101, 115, 47, 82, 101, 115, 111, 117, 114, 99, 101,
    75, 101, 121, 59, 76, 106, 97, 118, 97, 47, 108, 97, 110, 103, 47, 79, 98, 106, 101, 99, 116, 59, 41, 76,
    106, 97, 118, 97, 47, 108, 97, 110, 103, 47, 79, 98, 106, 101, 99, 116, 59, 8, 0, 57, 1, 0, 10, 97,
    109, 98, 101, 114, 95, 99, 104, 105, 112, 7, 0, 59, 1, 0, 17, 98, 114, 105, 100, 103, 101, 112, 114, 111,
    98, 101, 47, 80, 114, 111, 98, 101, 7, 0, 61, 1, 0, 31, 110, 101, 116, 47, 102, 97, 98, 114, 105, 99,
    109, 99, 47, 97, 112, 105, 47, 77, 111, 100, 73, 110, 105, 116, 105, 97, 108, 105, 122, 101, 114, 1, 0, 4,
    67, 111, 100, 101, 1, 0, 12, 111, 110, 73, 110, 105, 116, 105, 97, 108, 105, 122, 101, 1, 0, 12, 73, 110,
    110, 101, 114, 67, 108, 97, 115, 115, 101, 115, 1, 0, 10, 80, 114, 111, 112, 101, 114, 116, 105, 101, 115, 0,
    49, 0, 58, 0, 2, 0, 1, 0, 60, 0, 0, 0, 2, 0, 1, 0, 5, 0, 6, 0, 1, 0, 62, 0,
    0, 0, 17, 0, 1, 0, 1, 0, 0, 0, 5, 42, 183, 0, 1, 177, 0, 0, 0, 0, 0, 1, 0, 63,
    0, 6, 0, 1, 0, 62, 0, 0, 0, 102, 0, 7, 0, 4, 0, 0, 0, 90, 178, 0, 7, 18, 13, 18,
    15, 184, 0, 17, 184, 0, 23, 76, 16, 7, 61, 178, 0, 29, 43, 187, 0, 34, 89, 187, 0, 36, 89, 183,
    0, 38, 43, 182, 0, 39, 28, 6, 104, 182, 0, 43, 183, 0, 47, 184, 0, 50, 87, 178, 0, 7, 18, 13,
    18, 56, 184, 0, 17, 184, 0, 23, 78, 178, 0, 29, 45, 187, 0, 34, 89, 187, 0, 36, 89, 183, 0, 38,
    45, 182, 0, 39, 183, 0, 47, 184, 0, 50, 87, 177, 0, 0, 0, 0, 0, 1, 0, 64, 0, 0, 0, 10,
    0, 1, 0, 36, 0, 34, 0, 65, 0, 9,
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn helper_fields_and_rejections() {
        let Ok(dir)=std::env::var("FABRIC_PROBE_CLASSES") else{return};
        let bytes=|name:&str|std::fs::read(std::path::Path::new(&dir).join(format!("{name}.class"))).unwrap();
        let good=bytes("HelperProbe");
        assert_eq!(translate(&good,"bridgeprobe/HelperProbe","jar_helper_probe").unwrap(),vec![
            Item{path:"cobalt_chip".into(),stack:21},
            Item{path:"amber_chip".into(),stack:64},
            Item{path:"jade_chip".into(),stack:10},
        ]);
        for name in ["Recursive","UnsupportedHelper","DuplicateHelper","MutableField","UnusedHelper",
            "ForeignHelper","BadHelperStack","NoFieldInit","InstanceHelper"] {
            assert!(translate(&bytes(name),&format!("bridgeprobe/{name}"),"jar_helper_probe").is_err(),"{name}");
        }
        for n in 0..good.len(){
            assert!(translate(&good[..n],"bridgeprobe/HelperProbe","jar_helper_probe").is_err(),"{n}");
        }
        // Deterministic mutations must not panic, including the new call/field paths.
        let mut state=0x12345678u32;
        for _ in 0..25_000{
            state^=state<<13; state^=state>>17; state^=state<<5;
            let mut mutated=good.clone();
            let idx=(state as usize)%mutated.len();
            mutated[idx]^=(state>>24) as u8;
            let _=translate(&mutated,"bridgeprobe/HelperProbe","jar_helper_probe");
        }
    }
    #[test]
    fn rejects_invalid_input() {
        for data in [&[][..], &[0xca,0xfe,0xba,0xbe][..], &[0;64][..]] {
            assert!(translate(data,"bridgeprobe/Probe","jar_probe").is_err());
        }
    }
    #[test]
    fn translated_fixture_and_negative_cases() {
        // Run the fixture generator first; no proprietary libraries or classes required.
        let good=PROBE_CLASS;
        assert_eq!(translate(good,"bridgeprobe/Probe","jar_probe").unwrap(),vec![
            Item{path:"cobalt_chip".into(),stack:21}, Item{path:"amber_chip".into(),stack:64}]);
        if let Ok(dir)=std::env::var("FABRIC_PROBE_CLASSES") {
            let bytes=|name:&str|std::fs::read(std::path::Path::new(&dir).join(format!("{name}.class"))).unwrap();
            for name in ["Foreign","BadStack","Unsupported","Duplicate","Constructor","Fields"] {
                assert!(translate(&bytes(name),&format!("bridgeprobe/{name}"),"jar_probe").is_err(),"{name}");
            }
        }
        assert!(translate(good,"bridgeprobe/Other","jar_probe").is_err());
        assert!(translate(good,"bridgeprobe/Probe","foreign").is_err());
        for n in 0..good.len(){assert!(translate(&good[..n],"bridgeprobe/Probe","jar_probe").is_err(),"{n}");}
    }
}

