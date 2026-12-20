//! Static javap-backed API discovery and compilation of the generated JVM bridge.
//! Only javap, javac and jar run here, never a library's classes or processors.

#[path = "metadata.rs"]
mod metadata;
#[path = "object.rs"]
mod object;
#[path = "value.rs"]
mod value;

use super::{Context, Dependency, atomic_write};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TOOL_OUTPUT: u64 = 4 * 1024 * 1024;
const MAX_CLASSES: usize = 192;
const MAX_MEMBERS: usize = 2000;

pub(super) struct Generated {
    pub source: String,
    pub origin: Option<String>,
    pub inputs: Vec<PathBuf>,
}

struct Tools {
    java: PathBuf,
    version: String,
    javap: PathBuf,
    javac: PathBuf,
    jar: PathBuf,
}

fn safe_class(name: &str) -> bool {
    name.len() <= 240
        && name.split('.').all(|segment| {
            segment.as_bytes().first().is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
                && segment.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
}

fn find(binary: &str) -> Result<PathBuf, String> {
    let binary = binary.to_string() + std::env::consts::EXE_SUFFIX;
    for variable in ["CARROT_JAVA_HOME", "JAVA_HOME"] {
        if let Some(home) = std::env::var_os(variable) {
            let path = PathBuf::from(home).join("bin").join(&binary);
            if path.is_file() {
                return path.canonicalize().map_err(|e| format!("{}: {e}", path.display()));
            }
            return Err(format!("{variable} does not name a JDK with bin/{binary}"));
        }
    }
    let candidates = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&candidates).filter(|p| p.is_absolute()) {
        let path = dir.join(&binary);
        if path.is_file() {
            return path.canonicalize().map_err(|e| format!("{}: {e}", path.display()));
        }
    }
    Err(format!("Maven bindings require JDK 21; set CARROT_JAVA_HOME (missing {binary})"))
}

fn tool_vm_options(tool: &Path) -> impl Iterator<Item = String> {
    // JDK 21's UTF-8 default charset does not set the encoding for System.out/System.err.
    // In particular, redirected JDK tools on Windows may still use the native code page.
    // javap also emits localized labels that the binding scanner expects in English.
    let prefix = if tool.file_stem() == Some(OsStr::new("java")) { "-D" } else { "-J-D" };
    ["file.encoding=UTF-8", "stdout.encoding=UTF-8", "stderr.encoding=UTF-8", "user.language=en", "user.country=US"]
        .into_iter()
        .map(move |property| format!("{prefix}{property}"))
}

#[test]
fn both_jdk_launcher_styles_pin_stream_encodings() {
    for (tool, prefix) in [("java", "-D"), ("java.exe", "-D"), ("javap.exe", "-J-D"), ("jar", "-J-D")] {
        let flags: Vec<_> = tool_vm_options(Path::new(tool)).collect();
        for property in ["file.encoding", "stdout.encoding", "stderr.encoding"] {
            assert!(flags.contains(&format!("{prefix}{property}=UTF-8")));
        }
        assert!(flags.contains(&format!("{prefix}user.language=en")));
    }
}

fn run<I, S>(tool: &Path, args: I) -> Result<String, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut child = Command::new(tool)
        .args(tool_vm_options(tool))
        .args(args)
        .env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS")
        .env_remove("JDK_JAVA_OPTIONS")
        .env_remove("JDK_JAVAC_OPTIONS")
        .env_remove("CLASSPATH")
        // Keep the host locale for decoding OS path arguments. The VM properties
        // above make the textual tool protocol independent of that locale.
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start JDK tool {}: {e}", tool.display()))?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let collect = |pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            pipe.take(TOOL_OUTPUT + 1).read_to_end(&mut out)?;
            Ok::<_, std::io::Error>(out)
        })
    };
    let stdout = collect(Box::new(stdout));
    let stderr = collect(Box::new(stderr));
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| format!("cannot wait for JVM tool: {e}"))? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("JDK tool timed out: {}", tool.display()));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let collect = |task: std::thread::JoinHandle<std::io::Result<Vec<u8>>>| -> Result<Vec<u8>, String> {
        let out = task.join().map_err(|_| "JDK output reader panicked".to_string())?.map_err(|e| e.to_string())?;
        if out.len() as u64 > TOOL_OUTPUT {
            return Err("JDK tool output exceeded 4 MiB".into());
        }
        Ok(out)
    };
    let out = collect(stdout)?;
    let err = collect(stderr)?;
    if !status.success() {
        // Launcher errors can occur before Java sets its stream encodings. Preserve their
        // diagnostic context without using lossy bytes to derive any binding metadata.
        let detail = if err.is_empty() { &out } else { &err };
        return Err(format!(
            "JDK tool {} failed ({status}): {}",
            tool.display(),
            String::from_utf8_lossy(detail).chars().take(4000).collect::<String>()
        ));
    }
    let (stream, bytes) = if out.is_empty() { ("stderr", err) } else { ("stdout", out) };
    String::from_utf8(bytes).map_err(|_| format!("JDK tool {} {stream} is not UTF-8", tool.display()))
}

impl Tools {
    fn new(required: Option<&str>, building: bool) -> Result<Self, String> {
        let java = find("java")?;
        let sibling = |name| -> Result<PathBuf, String> {
            let bin = java.parent().ok_or("java has no bin directory")?;
            let path = bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            if path.is_file() {
                Ok(path)
            } else {
                Err(format!("Maven bindings require a full JDK; no {} next to java", path.display()))
            }
        };
        let version = run(&java, ["-version"])?;
        let observed = version
            .lines()
            .next()
            .and_then(|line| line.split('"').nth(1))
            .ok_or("could not read the Maven JVM toolchain version")?;
        let requested = required.unwrap_or("21");
        if requested != "21"
            && (!requested.starts_with("21.")
                || !requested.split('.').all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit())))
        {
            return Err("Maven jdk option must be 21 or an exact 21.x.y JDK release".into());
        }
        if observed.split('.').next() != Some("21") || (requested != "21" && observed != requested) {
            return Err(format!("Maven bindings require JDK {requested}; java reported {observed}"));
        }
        let javap = sibling("javap")?;
        let jar = sibling("jar")?;
        let javac = if building { sibling("javac")? } else { PathBuf::new() };
        Ok(Self { java, version, javap, javac, jar })
    }
}

#[derive(Clone, Debug)]
enum Ty {
    Unit,
    Bool,
    Byte,
    Short,
    Int,
    Long,
    Float,
    Double,
    String,
    Boxed(Box<Ty>),
    RequiredBoxed(Box<Ty>),
    Nullable(Box<Ty>),
    Enum { jvm: String, carrot: String },
    Record { jvm: String, carrot: String, fields: Vec<(String, Ty)>, setters: Vec<String> },
    Array(Box<Ty>),
    List(Box<Ty>),
    Map(Box<Ty>),
}

impl Ty {
    fn carrot(&self) -> String {
        match self {
            Self::Unit => "()",
            Self::Bool => "bool",
            Self::Byte => "i8",
            Self::Short => "i16",
            Self::Int => "i32",
            Self::Long => "i64",
            Self::Float => "f32",
            Self::Double => "f64",
            Self::String => "String",
            Self::Boxed(item) | Self::Nullable(item) => return format!("Option<{}>", item.carrot()),
            Self::RequiredBoxed(item) => return item.carrot(),
            Self::List(item) => return format!("List<{}>", item.carrot()),
            Self::Map(item) => return format!("Map<String, {}>", item.carrot()),
            Self::Enum { carrot, .. } | Self::Record { carrot, .. } => return carrot.clone(),
            Self::Array(item) => {
                return format!("List<{}>", if matches!(**item, Self::Byte) { "u8".into() } else { item.carrot() });
            }
        }
        .into()
    }

    fn java(&self) -> String {
        match self {
            Self::Unit => "void",
            Self::Bool => "boolean",
            Self::Byte => "byte",
            Self::Short => "short",
            Self::Int => "int",
            Self::Long => "long",
            Self::Float => "float",
            Self::Double => "double",
            Self::String => "String",
            Self::Nullable(item) => return item.java(),
            Self::Boxed(item) | Self::RequiredBoxed(item) => {
                return match **item {
                    Self::Bool => "Boolean",
                    Self::Byte => "Byte",
                    Self::Short => "Short",
                    Self::Int => "Integer",
                    Self::Long => "Long",
                    Self::Float => "Float",
                    Self::Double => "Double",
                    _ => unreachable!("only boxed primitive descriptors"),
                }
                .into();
            }
            Self::Enum { jvm, .. } | Self::Record { jvm, .. } => return jvm.clone(),
            Self::Array(item) => return format!("{}[]", item.java()),
            Self::List(item) => return format!("List<{}>", item.java()),
            Self::Map(item) => return format!("Map<String, {}>", item.java()),
        }
        .into()
    }

    fn refine(self, mask: &metadata::Mask) -> Option<Self> {
        let lookup = |i| mask.children.get(i);
        let refined = match self {
            Self::Boxed(item) if mask.nullable == Some(false) => Self::RequiredBoxed(item),
            Self::List(item) => Self::List(match lookup(0) {
                Some(mask) => Box::new(item.refine(mask)?),
                None => item,
            }),
            Self::Map(item) => {
                if lookup(0).is_some_and(|key| key.nullable == Some(true)) {
                    return None;
                }
                Self::Map(match lookup(1) {
                    Some(mask) => Box::new(item.refine(mask)?),
                    None => item,
                })
            }
            Self::Array(item) => Self::Array(match lookup(0) {
                Some(mask) => Box::new(item.refine(mask)?),
                None => item,
            }),
            ty => ty,
        };
        if mask.nullable == Some(true)
            && matches!(
                refined,
                Self::String | Self::List(_) | Self::Map(_) | Self::Array(_) | Self::Enum { .. } | Self::Record { .. }
            )
        {
            Some(Self::Nullable(Box::new(refined)))
        } else {
            Some(refined)
        }
    }

    fn value_nodes(&self) -> usize {
        match self {
            Self::Boxed(item)
            | Self::RequiredBoxed(item)
            | Self::Nullable(item)
            | Self::Array(item)
            | Self::List(item)
            | Self::Map(item) => 1 + item.value_nodes(),
            Self::Record { fields, .. } => 1 + fields.iter().map(|(_, item)| item.value_nodes()).sum::<usize>(),
            _ => 1,
        }
    }

    fn argument(&self, expression: &str) -> String {
        self.argument_at(expression, 0)
    }

    fn argument_at(&self, expression: &str, depth: usize) -> String {
        match self {
            Self::Unit => unreachable!(),
            Self::Bool => format!("truth({expression})"),
            Self::Byte => format!("(byte) integral({expression}, Byte.MIN_VALUE, Byte.MAX_VALUE)"),
            Self::Short => format!("(short) integral({expression}, Short.MIN_VALUE, Short.MAX_VALUE)"),
            Self::Int => format!("(int) integral({expression}, Integer.MIN_VALUE, Integer.MAX_VALUE)"),
            Self::Long => format!("integral({expression}, Long.MIN_VALUE, Long.MAX_VALUE)"),
            Self::Float => format!("single({expression})"),
            Self::Double => format!("decimal({expression})"),
            Self::String => format!("string({expression})"),
            Self::Boxed(item) => {
                format!(
                    "({expression} == null ? null : {}.valueOf({}))",
                    self.java(),
                    item.argument_at(expression, depth + 1),
                )
            }
            Self::RequiredBoxed(item) => {
                format!("{}.valueOf({})", self.java(), item.argument_at(expression, depth + 1))
            }
            Self::Nullable(item) => {
                format!("({expression} == null ? null : {})", item.argument_at(expression, depth + 1))
            }
            Self::Enum { jvm, .. } => format!("{jvm}.valueOf(string({expression}))"),
            Self::Record { jvm, fields, setters, .. } => {
                let scope = format!("record{depth}");
                let keys = fields.iter().map(|(name, _)| format!(", \"{name}\"")).collect::<String>();
                let arguments = fields
                    .iter()
                    .map(|(name, ty)| ty.argument_at(&format!("{scope}.get(\"{name}\")"), depth + 1))
                    .collect::<Vec<_>>();
                let construct = if setters.is_empty() {
                    format!("return new {jvm}({});", arguments.join(", "))
                } else {
                    let bean = format!("bean{depth}");
                    let mut code = format!("var {bean} = new {jvm}(); ");
                    for (setter, argument) in setters.iter().zip(arguments) {
                        use std::fmt::Write as _;
                        write!(code, "{bean}.{setter}({argument}); ").unwrap();
                    }
                    code.push_str(&format!("return {bean};"));
                    code
                };
                format!(
                    "((java.util.function.Function<Object, {jvm}>) input{depth} -> {{ Map<?,?> {scope} = record(input{depth}{keys}); {construct} }}).apply({expression})"
                )
            }
            Self::List(item) | Self::Map(item) => {
                let helper = if matches!(self, Self::List(_)) { "typedList" } else { "typedMap" };
                let value = format!("element{depth}");
                let element = item.argument_at(&value, depth + 1);
                format!("{helper}({expression}, {value} -> {element})")
            }
            Self::Array(item) => {
                let slot = format!("list{depth}.get(i{depth})");
                let v = if matches!(**item, Self::Byte) {
                    format!("(byte) integral({slot}, 0, 255)")
                } else {
                    item.argument_at(&slot, depth + 1)
                };
                format!(
                    "((java.util.function.Function<Object, {}>) array{depth} -> {{ List<?> list{depth} = list(array{depth}); {}[] out{depth} = new {}[list{depth}.size()]; for (int i{depth}=0;i{depth}<out{depth}.length;i{depth}++) out{depth}[i{depth}]={v}; return out{depth}; }}).apply({expression})",
                    self.java(),
                    item.java(),
                    item.java()
                )
            }
        }
    }
}

fn descriptor(
    text: &mut &str,
    allow_unit: bool,
    enums: &BTreeMap<String, JvmEnum>,
    records: &BTreeMap<String, JvmRecord>,
) -> Option<Ty> {
    let (ch, rest) = text.split_at_checked(1)?;
    *text = rest;
    Some(match ch {
        "V" if allow_unit => Ty::Unit,
        "Z" => Ty::Bool,
        "B" => Ty::Byte,
        "S" => Ty::Short,
        "I" => Ty::Int,
        "J" => Ty::Long,
        "F" => Ty::Float,
        "D" => Ty::Double,
        "[" if !rest.starts_with('[') => Ty::Array(Box::new(descriptor(text, false, enums, records)?)),
        "L" => {
            let (class, tail) = rest.split_once(';')?;
            *text = tail;
            let boxed = match class {
                "java/lang/String" => return Some(Ty::String),
                "java/lang/Boolean" => Ty::Bool,
                "java/lang/Byte" => Ty::Byte,
                "java/lang/Short" => Ty::Short,
                "java/lang/Integer" => Ty::Int,
                "java/lang/Long" => Ty::Long,
                "java/lang/Float" => Ty::Float,
                "java/lang/Double" => Ty::Double,
                _ => {
                    let jvm = class.replace('/', ".");
                    if let Some(shape) = enums.get(&jvm) {
                        return Some(Ty::Enum { jvm, carrot: shape.name.clone() });
                    }
                    let shape = records.get(&jvm)?;
                    return Some(Ty::Record {
                        jvm,
                        carrot: shape.name.clone(),
                        fields: shape.fields.clone(),
                        setters: shape.setters.clone(),
                    });
                }
            };
            Ty::Boxed(Box::new(boxed))
        }
        _ => return None,
    })
}

/// javap prints concrete generic Signature attributes as Java types, but arguments may contain
/// type-argument commas. Split only at angle-bracket depth zero and reject malformed signatures.
fn split_types(source: &str) -> Option<Vec<&str>> {
    if source.is_empty() {
        return Some(Vec::new());
    }
    let mut depth = 0_usize;
    let mut start = 0;
    let mut result = Vec::new();
    for (at, ch) in source.char_indices() {
        match ch {
            '<' => {
                depth += 1;
                if depth > 12 {
                    return None;
                }
            }
            '>' => depth = depth.checked_sub(1)?,
            ',' if depth == 0 => {
                result.push(source[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    result.push(source[start..].trim());
    if result.iter().any(|ty| ty.is_empty()) {
        return None;
    }
    Some(result)
}

fn declaration_types<'a>(declaration: &'a str, name: &str, constructor: bool) -> Option<(Vec<&'a str>, &'a str)> {
    let (prefix, arguments) = if let Some((head, tail)) = declaration.split_once('(') {
        (head.trim_end(), split_types(tail.split_once(')')?.0)?)
    } else {
        (declaration.strip_suffix(';')?.trim_end(), Vec::new())
    };
    let mut output = prefix.strip_suffix(name)?.trim_end();
    if constructor {
        return (output == "public").then_some((arguments, "void"));
    }
    while let Some((head, tail)) = output.split_once(' ') {
        if matches!(
            head,
            "public"
                | "static"
                | "final"
                | "abstract"
                | "synchronized"
                | "native"
                | "strictfp"
                | "default"
                | "transient"
                | "volatile"
        ) {
            output = tail.trim_start();
        } else {
            break;
        }
    }
    // A type variable or method generic declaration does not describe a concrete wire type.
    if output.is_empty() || output.starts_with('<') {
        return None;
    }
    Some((arguments, output))
}

fn source_type(
    source: &str,
    enums: &BTreeMap<String, JvmEnum>,
    records: &BTreeMap<String, JvmRecord>,
    depth: usize,
) -> Option<Ty> {
    if depth > 12 {
        return None;
    }
    let source = source.strip_prefix("? extends ").unwrap_or(source);
    if let Some((base, rest)) = source.split_once('<') {
        let arguments = split_types(rest.strip_suffix('>')?)?;
        return match (base, arguments.as_slice()) {
            ("java.util.List", [item]) => Some(Ty::List(Box::new(source_type(item, enums, records, depth + 1)?))),
            ("java.util.Map", ["java.lang.String", item]) => {
                Some(Ty::Map(Box::new(source_type(item, enums, records, depth + 1)?)))
            }
            _ => None,
        };
    }
    let (element, array) = source.strip_suffix("[]").map_or((source, false), |element| (element, true));
    let binary = match element {
        "boolean" => "Z".to_string(),
        "byte" => "B".to_string(),
        "short" => "S".to_string(),
        "int" => "I".to_string(),
        "long" => "J".to_string(),
        "float" => "F".to_string(),
        "double" => "D".to_string(),
        _ if safe_class(element) => format!("L{};", element.replace('.', "/")),
        _ => return None,
    };
    let erased = if array { format!("[{binary}") } else { binary };
    descriptor(&mut erased.as_str(), false, enums, records)
}

/// A Kotlin suspend declaration has one synthetic trailing Continuation parameter.
fn continuation_type(
    declaration: &str,
    enums: &BTreeMap<String, JvmEnum>,
    records: &BTreeMap<String, JvmRecord>,
) -> Option<(Ty, String)> {
    let source = declaration.strip_prefix("kotlin.coroutines.Continuation<")?.strip_suffix('>')?;
    let source = source.strip_prefix("? super ").unwrap_or(source);
    if source == "kotlin.Unit" {
        return Some((Ty::Unit, "kotlin.Unit".into()));
    }
    let kind = source_type(source, enums, records, 0)?;
    let java = kind.java();
    Some((kind, java))
}

fn java_invocation(receiver: &str, name: &str, arguments: &str, continuation: Option<&str>) -> String {
    if let Some(kind) = continuation {
        let arguments =
            if arguments.is_empty() { "continuation".to_string() } else { format!("{arguments}, continuation") };
        return format!(
            "awaitKotlin((kotlin.coroutines.Continuation<{kind}> continuation) -> {receiver}.{name}({arguments}))"
        );
    }
    format!("{receiver}.{name}({arguments})")
}

fn signature_descriptor(
    text: &mut &str,
    source: &str,
    allow_unit: bool,
    enums: &BTreeMap<String, JvmEnum>,
    records: &BTreeMap<String, JvmRecord>,
) -> Option<Ty> {
    for (erased, map) in [("Ljava/util/List;", false), ("Ljava/util/Map;", true)] {
        if let Some(tail) = text.strip_prefix(erased) {
            let shape = source_type(source, enums, records, 0)?;
            if !matches!((&shape, map), (Ty::List(_), false) | (Ty::Map(_), true)) {
                return None;
            }
            *text = tail;
            return Some(shape);
        }
    }
    // Generic containers with an erased non-container descriptor, and generic arrays, must
    // not silently acquire a shape with different Java type parameters.
    if source.contains('<') {
        return None;
    }
    descriptor(text, allow_unit, enums, records)
}

#[derive(Debug)]
struct Member {
    class: String,
    name: String,
    signature: String,
    args: Vec<Ty>,
    names: Vec<String>,
    result: Ty,
    field: bool,
    singleton: bool,
    object: Option<String>,
    constructor: bool,
    continuation: Option<String>,
}

#[derive(Default)]
struct JvmEnum {
    name: String,
    variants: Vec<String>,
}

fn class_name(line: &str) -> Option<&str> {
    let mut tokens = line.split_ascii_whitespace();
    while let Some(word) = tokens.next() {
        if matches!(word, "class" | "interface" | "enum") {
            return tokens.next()?.split('<').next().filter(|name| safe_class(name));
        }
    }
    None
}

fn public_enums(text: &str) -> BTreeMap<String, JvmEnum> {
    let mut enums = BTreeMap::<String, JvmEnum>::new();
    let mut owner = "";
    let mut candidate = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with("public ") {
            if let Some(name) = class_name(line) {
                owner = if line.contains(&format!("extends java.lang.Enum<{name}>")) { name } else { "" };
            }
            candidate = line
                .strip_prefix("public static final ")
                .and_then(|line| line.strip_suffix(';'))
                .and_then(|fields| fields.split_once(' '))
                .filter(|(ty, variant)| *ty == owner && !variant.contains('.') && safe_class(variant))
                .map(|(_, variant)| variant);
        }
        if line.starts_with("flags: ")
            && line.split_ascii_whitespace().any(|flag| flag.trim_end_matches(',') == "ACC_ENUM")
            && let Some(variant) = candidate.take()
        {
            enums.entry(owner.to_string()).or_default().variants.push(variant.to_string());
        }
    }
    let mut names = BTreeSet::new();
    for (index, (owner, shape)) in enums.iter_mut().enumerate() {
        let stem = owner.rsplit('.').next().unwrap();
        let mut name = format!("Jvm{stem}");
        let mut salt = 0;
        while !names.insert(name.clone()) {
            name = format!("Jvm{index}_{salt}_{stem}");
            salt += 1;
        }
        shape.name = name;
    }
    // A caller must be able to represent every actual constant. Do not silently drop one.
    enums.retain(|_, shape| {
        shape.variants.iter().all(|variant| carrot_syntax::token::TokenKind::keyword(variant).is_none())
    });
    enums
}

#[derive(Default)]
struct JvmRecord {
    name: String,
    fields: Vec<(String, Ty)>,
    getters: Vec<String>,
    setters: Vec<String>,
}

fn public_records(
    text: &str,
    enums: &BTreeMap<String, JvmEnum>,
    methods: Option<&metadata::Methods>,
) -> BTreeMap<String, JvmRecord> {
    let mut records = BTreeMap::<String, JvmRecord>::new();
    let mut owner = "";
    let mut active = false;
    let mut field: Option<String> = None;
    let mut invalid = BTreeSet::new();
    let empty = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if line.starts_with("public ")
            && let Some(name) = class_name(line)
        {
            owner = if line.contains("extends java.lang.Record") { name } else { "" };
            active = false;
            field = None;
        }
        if owner.is_empty() {
            continue;
        }
        if line == "Record:" {
            active = true;
            records.insert(owner.to_string(), JvmRecord::default());
        } else if active && !line.is_empty() && !line.starts_with(' ') {
            active = false;
        }
        if !active {
            continue;
        }
        if let Some(mut kind) = trimmed.strip_prefix("descriptor: ")
            && let Some(name) = field.take()
        {
            let signature = format!("(){kind}");
            let mut ty = descriptor(&mut kind, false, enums, &empty);
            if let Some(found) = methods.and_then(|table| table.get(&(owner.into(), name.clone(), signature))) {
                ty = ty.and_then(|ty| ty.refine(&found.result));
            }
            if let Some(ty) = ty
                && kind.is_empty()
            {
                records.get_mut(owner).unwrap().fields.push((name, ty));
            } else {
                invalid.insert(owner);
            }
        } else if line.starts_with("  ")
            && !line.starts_with("   ")
            && let Some(field_text) = trimmed.strip_suffix(';')
        {
            if let Some(name) = field_text.split_ascii_whitespace().last()
                && safe_class(name)
                && !name.contains('.')
                && carrot_syntax::token::TokenKind::keyword(name).is_none()
            {
                field = Some(name.to_string());
            } else {
                invalid.insert(owner);
            }
        }
    }
    let mut names: BTreeSet<_> = enums.values().map(|shape| shape.name.clone()).collect();
    records.retain(|owner, shape| {
        !invalid.contains(owner.as_str()) && !shape.fields.is_empty() && shape.fields.len() <= 24
    });
    for (index, (owner, shape)) in records.iter_mut().enumerate() {
        let stem = owner.rsplit('.').next().unwrap();
        let mut name = format!("Jvm{stem}");
        let mut salt = 0;
        while !names.insert(name.clone()) {
            name = format!("JvmRecord{index}_{salt}_{stem}");
            salt += 1;
        }
        shape.name = name;
    }
    records
}

fn parse_members(
    text: &str,
    enums: &BTreeMap<String, JvmEnum>,
    records: &BTreeMap<String, JvmRecord>,
    metadata: Option<&metadata::Methods>,
    managed: &BTreeMap<String, String>,
) -> Result<(Vec<Member>, Vec<String>), String> {
    let mut result = Vec::new();
    let mut notes = Vec::new();
    // Kotlin's standard JVM object layout exposes the shared object through a public static
    // INSTANCE of its own class. Read the field's declaration only, not its value.
    let mut objects = BTreeSet::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix("public static final ").and_then(|line| line.strip_suffix(" INSTANCE;"))
            && safe_class(name)
        {
            objects.insert(name);
        }
    }
    let mut class = "";
    let mut declaration = "";
    for line in text.lines().map(str::trim) {
        if line.ends_with('{') && line.starts_with("public ") {
            class = class_name(line).unwrap_or("");
            continue;
        }
        if let Some(mut kind) = line.strip_prefix("descriptor: ").filter(|_| !declaration.is_empty()) {
            let signature = std::mem::take(&mut declaration);
            if !safe_class(class) {
                continue;
            }
            let field = !kind.starts_with('(');
            let name = signature
                .split(['(', ';'])
                .next()
                .and_then(|prefix| prefix.split_ascii_whitespace().last())
                .unwrap_or("");
            let is_static = signature.split_ascii_whitespace().any(|w| w == "static");
            let object = if is_static { None } else { managed.get(class) };
            let constructor = object.is_some() && name == class && !field;
            let method = if constructor { "<init>" } else { name };
            let function = metadata.and_then(|table| table.get(&(class.into(), method.into(), kind.into())));
            let singleton = !is_static && !field && objects.contains(class) && object.is_none();
            let member = (|| {
                if !safe_class(name)
                    || (!constructor && name.contains('.'))
                    || (!is_static && !singleton && object.is_none())
                    || (object.is_some() && name == "close")
                    || signature.contains("...")
                    || name == "main"
                    || name.contains('$')
                {
                    return None;
                }
                let (mut declared_args, declared_result) = declaration_types(signature, name, constructor)?;
                let mut coroutine = None;
                let mut args = Vec::new();
                if let Some(args_start) = kind.strip_prefix('(') {
                    kind = args_start;
                    if function.is_some_and(|function| function.suspend) {
                        if constructor {
                            return None;
                        }
                        coroutine = Some(continuation_type(declared_args.pop()?, enums, records)?);
                    }
                    for declared in declared_args {
                        args.push(signature_descriptor(&mut kind, declared, false, enums, records)?);
                    }
                    if coroutine.is_some() {
                        kind = kind.strip_prefix("Lkotlin/coroutines/Continuation;")?;
                    }
                    kind = kind.strip_prefix(')')?;
                } else if object.is_none() && !signature.split_ascii_whitespace().any(|w| w == "final") {
                    return None;
                }
                let mut continuation = None;
                let mut return_ty = if let Some((result, java)) = coroutine {
                    kind = kind.strip_prefix("Ljava/lang/Object;")?;
                    continuation = Some(java);
                    result
                } else {
                    signature_descriptor(&mut kind, declared_result, !field, enums, records)?
                };
                if !kind.is_empty()
                    || args.len() > 24
                    || return_ty.value_nodes() + args.iter().map(Ty::value_nodes).sum::<usize>() > 512
                {
                    return None;
                }
                let mut names = (0..args.len()).map(|i| format!("arg{i}")).collect::<Vec<_>>();
                if let Some(function) = function.filter(|row| row.params.len() == args.len()) {
                    return_ty = return_ty.refine(&function.result)?;
                    let mut reserved = names.iter().cloned().collect::<BTreeSet<_>>();
                    for (i, ((name, mask), ty)) in function.params.iter().zip(args.iter_mut()).enumerate() {
                        *ty = ty.clone().refine(mask)?;
                        if name != "_"
                            && !matches!(
                                name.as_str(),
                                "module" | "request" | "reply" | "success" | "failure" | "session"
                            )
                            && carrot_syntax::token::TokenKind::keyword(name).is_none()
                            && reserved.insert(name.clone())
                        {
                            names[i].clone_from(name);
                        }
                    }
                }
                Some(Member {
                    class: class.into(),
                    name: name.into(),
                    signature: signature.into(),
                    args,
                    names,
                    result: return_ty,
                    field,
                    singleton,
                    object: object.cloned(),
                    constructor,
                    continuation,
                })
            })();
            if let Some(member) = member {
                result.push(member);
            } else {
                notes.push(format!("Skipped {class}: {signature}"));
            }
            if result.len() + notes.len() > MAX_MEMBERS {
                return Err("Maven binding has more than 2000 members; select fewer classes".into());
            }
        } else if line.starts_with("public ") && line.ends_with(';') {
            declaration = line;
        }
    }
    result.sort_by(|a, b| (&a.class, &a.name, &a.signature).cmp(&(&b.class, &b.name, &b.signature)));
    let mut counts = BTreeMap::new();
    for item in &result {
        *counts.entry((item.class.clone(), item.name.clone())).or_insert(0_u32) += 1;
    }
    result.retain(|item| {
        let unique = counts[&(item.class.clone(), item.name.clone())] == 1;
        if !unique {
            notes.push(format!("Skipped ambiguous overload {}: {}", item.class, item.signature));
        }
        unique
    });
    notes.sort();
    notes.dedup();
    Ok((result, notes))
}

fn snake(text: &str) -> String {
    let mut out = String::new();
    let mut previous_lowercase = false;
    for ch in text.chars() {
        if ch.is_ascii_uppercase() && previous_lowercase {
            out.push('_');
        }
        out.push(ch.to_ascii_lowercase());
        previous_lowercase = ch.is_ascii_lowercase() || ch.is_ascii_digit();
    }
    out
}

fn portable(path: &Path) -> Result<String, String> {
    let path = path.to_str().ok_or("Maven paths must be representable as UTF-8")?;
    if path.chars().any(char::is_control) {
        return Err("Maven paths must not contain control characters".into());
    }
    #[cfg(windows)]
    {
        if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
            return Ok(format!(r"\\{unc}"));
        }
        if let Some(disk) = path.strip_prefix(r"\\?\") {
            return Ok(disk.to_string());
        }
    }
    Ok(path.to_string())
}

fn ct_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '{' => out.push_str("{{"),
            '}' => out.push_str("}}"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn manifest(jars: &[PathBuf]) -> Result<String, String> {
    let class_path =
        jars.iter().map(|path| crate::foreign::file_path_url(path)).collect::<Result<Vec<_>, _>>()?.join(" ");
    let mut text = String::from("Manifest-Version: 1.0\nMain-Class: CarrotMavenAdapter\n");
    // UTF-8 is percent-encoded, so a fixed-width slice is also a byte width.
    let entry = format!("Class-Path: {class_path}");
    if entry.len() > 65_000 {
        return Err("Maven runtime class path is longer than the JAR manifest format permits".into());
    }
    for (i, chunk) in entry.as_bytes().chunks(69).enumerate() {
        if i != 0 {
            text.push(' ');
        }
        text.push_str(std::str::from_utf8(chunk).unwrap());
        text.push('\n');
    }
    text.push('\n');
    Ok(text)
}

fn class_path(jars: &[PathBuf]) -> Result<std::ffi::OsString, String> {
    std::env::join_paths(jars).map_err(|e| format!("invalid Maven JVM classpath: {e}"))
}

fn compile(
    tools: &Tools,
    jars: &[PathBuf],
    cache: &Path,
    adapter: &Path,
    dispatch: &[String],
    suspend: bool,
    shape_writers: &str,
) -> Result<(), String> {
    let start = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos();
    let scratch = cache.join(format!(".jvm-build-{}-{start:X}", std::process::id()));
    fs::create_dir(&scratch).map_err(|e| format!("cannot create JVM adapter scratch directory: {e}"))?;
    let result = (|| {
        let java = scratch.join("CarrotMavenAdapter.java");
        let helper = if suspend { include_str!("suspend.java") } else { "" };
        let text = include_str!("bridge.java")
            .replace("/*CARROT_DISPATCH*/", &dispatch.join("\n"))
            .replace("/*CARROT_SUSPEND*/", helper)
            .replace("/*CARROT_VALUE_WRITERS*/", shape_writers);
        atomic_write(&java, text.as_bytes())?;
        let javac_args = [
            "-proc:none".into(), // never discover annotation processors from artifact JARs
            "-g:none".into(),
            "--release".into(),
            "21".into(),
            "-encoding".into(),
            "UTF-8".into(),
            "-classpath".into(),
            class_path(jars)?,
            "-d".into(),
            scratch.as_os_str().to_os_string(),
            java.into_os_string(),
        ];
        run(&tools.javac, javac_args)?;
        let mf = scratch.join("MANIFEST.MF");
        atomic_write(&mf, manifest(jars)?.as_bytes())?;
        let archive = scratch.join("adapter.jar");
        let mut args = vec![
            OsStr::new("--create"),
            OsStr::new("--date=1980-01-01T00:00:02Z"),
            OsStr::new("--file"),
            archive.as_os_str(),
            OsStr::new("--manifest"),
            mf.as_os_str(),
        ];
        let classes =
            ["CarrotMavenAdapter.class", "CarrotMavenAdapter$Parser.class", "CarrotMavenAdapter$Handles.class"];
        let extra = ["CarrotMavenAdapter$KotlinSuspend.class", "CarrotMavenAdapter$KotlinCompletion.class"];
        for file in classes.iter().chain(extra.iter().filter(|_| suspend)) {
            args.extend([OsStr::new("-C"), scratch.as_os_str(), OsStr::new(file)]);
        }
        run(&tools.jar, args)?;
        let data = fs::read(&archive).map_err(|e| format!("cannot read generated JVM adapter: {e}"))?;
        atomic_write(adapter, &data)
    })();
    let _ = fs::remove_dir_all(&scratch);
    result
}

pub(super) fn generate(
    dep: &Dependency,
    cx: &Context<'_>,
    jars: &[PathBuf],
    selected: &[String],
    objects: &[String],
    beans: &[String],
    jdk: Option<&str>,
) -> Result<Generated, String> {
    let tools = Tools::new(jdk, cx.build)?;
    let first = jars.first().ok_or("Maven resolution produced no JARs")?;
    fs::create_dir_all(cx.cache).map_err(|e| format!("cannot create Maven adapter cache: {e}"))?;
    let archive_paths = jars.iter().map(|path| portable(path)).collect::<Result<Vec<_>, _>>()?.join("\n");
    let verified = cx.cache.join("maven-verified");
    let verifier = include_str!("verify.java");
    let verification = carrot_sha256::hex(format!("{}\n{verifier}\n{archive_paths}", tools.version).as_bytes());
    if fs::read_to_string(&verified).ok().as_deref() != Some(&verification) {
        let verify_path = cx.cache.join("CarrotMavenVerify.java");
        let archive_list = cx.cache.join("maven-archive-paths.txt");
        atomic_write(&verify_path, verifier.as_bytes())?;
        atomic_write(&archive_list, archive_paths.as_bytes())?;
        run(&tools.java, [verify_path.as_os_str(), archive_list.as_os_str()])?;
        atomic_write(&verified, verification.as_bytes())?;
    }
    let listing = run(&tools.jar, [OsStr::new("--list"), OsStr::new("--file"), first.as_os_str()])?;
    let classes: BTreeSet<_> = listing
        .lines()
        .filter_map(|path| path.strip_suffix(".class"))
        .filter(|path| !path.starts_with("META-INF/") && !path.contains('$'))
        .map(|path| path.replace('/', "."))
        .filter(|class| safe_class(class))
        .collect();
    let classes: BTreeSet<_> = if selected.is_empty() {
        classes
    } else {
        for class in selected {
            if !classes.contains(class) {
                return Err(format!("Maven package {} does not contain requested public class {class:?}", dep.package));
            }
        }
        selected.iter().cloned().collect()
    };
    if classes.len() > MAX_CLASSES {
        return Err(format!(
            "Maven package {} exposes {} classes; use classes = [...] to select at most {MAX_CLASSES}",
            dep.package,
            classes.len()
        ));
    }
    let dump = if classes.is_empty() {
        String::new()
    } else {
        let mut args = vec![
            "-public".into(),
            "-s".into(),
            "--multi-release".into(),
            "21".into(),
            "-classpath".into(),
            class_path(jars)?,
        ];
        args.extend(classes.iter().map(std::ffi::OsString::from));
        run(&tools.javap, args)?
    };
    let data_types = dump
        .lines()
        .filter(|line| {
            line.starts_with("public ")
                && (line.contains("extends java.lang.Enum<") || line.contains("extends java.lang.Record"))
        })
        .filter_map(class_name)
        .collect::<BTreeSet<_>>();
    let verbose = if data_types.is_empty() {
        String::new()
    } else {
        let mut args = vec![
            "-v".into(),
            "-public".into(),
            "--multi-release".into(),
            "21".into(),
            "-classpath".into(),
            class_path(jars)?,
        ];
        args.extend(data_types.into_iter().map(std::ffi::OsString::from));
        run(&tools.javap, args)?
    };
    let enums = public_enums(&verbose);
    let kotlin = metadata::inspect(&tools, cx.cache, first, &classes)?;
    let mut records = public_records(&verbose, &enums, kotlin.as_ref());
    let refused_values = value::append_values(&dump, &enums, &mut records, kotlin.as_ref(), beans)?;
    let mut managed = BTreeMap::new();
    let mut used: BTreeSet<_> = enums
        .values()
        .map(|shape| shape.name.clone())
        .chain(records.values().map(|shape| shape.name.clone()))
        .collect();
    for (i, object) in objects.iter().enumerate() {
        let concrete = dump.lines().any(|line| {
            line.starts_with("public ")
                && line.ends_with('{')
                && line.split_ascii_whitespace().any(|t| t == "class")
                && !line.split_ascii_whitespace().any(|t| t == "abstract")
                && class_name(line) == Some(object)
        });
        if !classes.contains(object) || !concrete || enums.contains_key(object) || records.contains_key(object) {
            return Err(format!("Maven objects requires selected concrete, public non-record classes: {object:?}"));
        }
        let stem = object.rsplit('.').next().unwrap();
        let mut name = format!("Jvm{stem}");
        let mut salt = 0;
        while !used.insert(name.clone()) {
            name = format!("JvmObject{i}_{salt}_{stem}");
            salt += 1;
        }
        if managed.insert(object.clone(), name).is_some() {
            return Err(format!("Maven managed JVM class repeated: {object}"));
        }
    }
    let (members, notes) = parse_members(&dump, &enums, &records, kotlin.as_ref(), &managed)?;
    for class in managed.keys() {
        if !members.iter().any(|member| member.class == *class && member.constructor) {
            return Err(format!("Maven managed JVM class {class:?} has no unambiguous supported public constructor"));
        }
    }
    let api = cx.cache.join("maven-api.txt");
    atomic_write(&api, dump.as_bytes())?;
    let adapter = cx.cache.join("maven-adapter.jar");
    let mut source = format!("//! Generated JVM declarations for {} {}.\n", dep.package, dep.version);
    use std::fmt::Write;
    if kotlin.is_none() && dump.lines().any(|line| line.starts_with("Compiled from ") && line.ends_with(".kt\"")) {
        source.push_str(
            "//! Set CARROT_KOTLIN_HOME to Kotlin 2.2.21 to inspect nested Kotlin nullability and parameter names.\n",
        );
    }
    for note in notes.into_iter().chain(refused_values) {
        writeln!(source, "//! {note}").unwrap();
    }
    if !members.is_empty() {
        source.push_str(
            "use std.time.Duration\n\nuse kotlin.Module\n\n\
             /// A checked or runtime exception thrown by the JVM call.\n\
             error enum JvmCallError {\n\
                 Exception { type_name: String, description: String } \"{type_name}: {description}\",\n\
                 InvalidReply \"JVM reply did not contain exactly one outcome\",\n\
             }\n\n\
             priv struct JvmFault : Deserialize { type_name: String, description: String }\n\n",
        );
    }
    for (jvm, shape) in &enums {
        writeln!(source, "/// JVM enum \x60{jvm}\x60.").unwrap();
        writeln!(source, "enum {} : Eq, Debug, Copy, Serialize, Deserialize {{", shape.name).unwrap();
        for variant in &shape.variants {
            writeln!(source, "    {variant},").unwrap();
        }
        source.push_str("}\n\n");
    }
    for (jvm, shape) in &records {
        let kind = if !shape.setters.is_empty() {
            "Java bean"
        } else if !shape.getters.is_empty() {
            "Kotlin data class"
        } else {
            "JVM record"
        };
        writeln!(source, "/// {kind} \x60{jvm}\x60.").unwrap();
        writeln!(source, "struct {} : Serialize, Deserialize {{", shape.name).unwrap();
        for (field, kind) in &shape.fields {
            writeln!(source, "    {field}: {},", kind.carrot()).unwrap();
        }
        source.push_str("}\n\n");
    }
    let suspend = members.iter().any(|member| member.continuation.is_some());
    let mut object_scope = object::Scope::default();
    let adapter_name = portable(&adapter)?;
    if !managed.is_empty() {
        object::Scope::header(&mut source, &managed, &portable(&tools.java)?, &adapter_name);
    }
    let mut dispatch = Vec::new();
    let mut published = BTreeSet::new();
    for (i, member) in members.into_iter().enumerate() {
        if let Some(owner) = &member.object {
            dispatch.push(object_scope.method(&mut source, &member, owner, &adapter_name, i));
            continue;
        }
        let owner = member.class.rsplit('.').next().unwrap();
        // Keep Kotlin top-level functions as short as module-level Python/JavaScript bindings.
        let preferred = if owner.ends_with("Kt") {
            snake(&member.name)
        } else {
            format!("{}_{}", snake(owner), snake(&member.name))
        };
        let fallback = matches!(
            preferred.as_str(),
            "as" | "break"
                | "case"
                | "const"
                | "continue"
                | "else"
                | "enum"
                | "error"
                | "false"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "is"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "mut"
                | "priv"
                | "pub"
                | "return"
                | "self"
                | "static"
                | "struct"
                | "trait"
                | "true"
                | "type"
                | "use"
                | "where"
                | "while"
        );
        let name = if !fallback
            && (managed.is_empty() || preferred != "open_session")
            && published.insert(preferred.clone())
        {
            preferred
        } else {
            // Reserve every final spelling, including for collisions differing only in camel-case.
            (0..).map(|salt| format!("jvm_{i}_{salt}_{preferred}")).find(|name| published.insert(name.clone())).unwrap()
        };
        let args = member.args.iter().enumerate().map(|(i, t)| format!("arg{i}: {}", t.carrot())).collect::<Vec<_>>();
        let parameters = member
            .args
            .iter()
            .zip(&member.names)
            .map(
                |(ty, name)| {
                    if matches!(ty, Ty::String) { format!("{name}: str") } else { format!("{name}: {}", ty.carrot()) }
                },
            )
            .collect::<Vec<_>>();
        let names = member
            .args
            .iter()
            .zip(&member.names)
            .enumerate()
            .map(|(i, (ty, name))| {
                if matches!(ty, Ty::String) {
                    format!("arg{i}: {name}.to_string()")
                } else if name == &format!("arg{i}") {
                    name.clone()
                } else {
                    format!("arg{i}: {name}")
                }
            })
            .collect::<Vec<_>>();
        let call_args = member
            .args
            .iter()
            .enumerate()
            .map(|(i, t)| t.argument(&format!("args.get(\"arg{i}\")")))
            .collect::<Vec<_>>();
        let packet = format!("JvmArgs{i}");
        let result = member.result.carrot();
        if args.is_empty() {
            writeln!(source, "priv struct {packet} : Serialize {{ noop: bool }}\n").unwrap();
        } else {
            writeln!(source, "priv struct {packet} : Serialize {{ {} }}\n", args.join(", ")).unwrap();
        }
        let reply_value = if matches!(member.result, Ty::Unit) { "bool" } else { result.as_str() };
        writeln!(source, "priv struct JvmValue{i} : Deserialize {{ value: {reply_value} }}").unwrap();
        writeln!(
            source,
            "priv struct JvmReply{i} : Deserialize {{ success: Option<JvmValue{i}>, failure: Option<JvmFault> }}\n"
        )
        .unwrap();
        writeln!(source, "/// JVM API: `{}` ({}).", member.signature, member.class).unwrap();
        writeln!(source, "fn {name}({}): Result<{result}> {{", parameters.join(", ")).unwrap();
        writeln!(
            source,
            "    let module = Module.new({}, {})?",
            ct_string(&portable(&tools.java)?),
            ct_string(&portable(&adapter)?)
        )
        .unwrap();
        writeln!(
            source,
            "    let request = {packet} {{ {} }}",
            if names.is_empty() { "noop: false".to_string() } else { names.join(", ") }
        )
        .unwrap();
        writeln!(
            source,
            "    let reply = module.invoke_with_timeout<{packet}, JvmReply{i}>(\"op_{i}\", &request, Duration.from_secs(10))?"
        ).unwrap();
        source.push_str(
            "    if let Option.Some(failure) = reply.failure {\n\
                 if reply.success.is_some() { return Result.Err(JvmCallError.InvalidReply) }\n\
                 return Result.Err(JvmCallError.Exception { type_name: failure.type_name, description: failure.description })\n\
             }\n",
        );
        if matches!(member.result, Ty::Unit) {
            source.push_str(
                "    if let Option.Some(success) = reply.success {\n\
                     if success.value { return Result.Ok(()) }\n\
                 }\n",
            );
        } else {
            source.push_str("    if let Option.Some(success) = reply.success { return Result.Ok(success.value) }\n");
        }
        source.push_str("    Result.Err(JvmCallError.InvalidReply)\n}\n\n");
        let expression = if member.field {
            format!("{}.{}", member.class, member.name)
        } else {
            let receiver = if member.singleton { format!("{}.INSTANCE", member.class) } else { member.class };
            java_invocation(&receiver, &member.name, &call_args.join(", "), member.continuation.as_deref())
        };
        if matches!(member.result, Ty::Unit) {
            dispatch.push(format!("            case \"op_{i}\" -> {{ {expression}; yield true; }}"));
        } else {
            dispatch.push(format!("            case \"op_{i}\" -> {expression};"));
        }
    }
    object_scope.end(&mut source);
    if cx.build && !dispatch.is_empty() {
        let inputs = format!(
            "{source}\n{}\n{}\n{}",
            tools.version,
            carrot_sha256::hex(format!("{}{}", include_str!("bridge.java"), include_str!("suspend.java")).as_bytes()),
            manifest(jars)?
        );
        let fingerprint = carrot_sha256::hex(inputs.as_bytes());
        let hash_path = cx.cache.join("maven-adapter.sha256");
        let valid = fs::read_to_string(&hash_path).ok().is_some_and(|entry| {
            entry.split_once(' ').is_some_and(|(key, digest)| {
                key == fingerprint && fs::read(&adapter).ok().is_some_and(|data| carrot_sha256::hex(&data) == digest)
            })
        });
        if !valid {
            compile(&tools, jars, cx.cache, &adapter, &dispatch, suspend, &value::writers(&records))?;
            let bytes = fs::read(&adapter).map_err(|e| format!("cannot re-read generated Maven adapter: {e}"))?;
            atomic_write(&hash_path, format!("{fingerprint} {}", carrot_sha256::hex(&bytes)).as_bytes())?;
        }
    }
    Ok(Generated { source, origin: Some(api.to_string_lossy().into_owned()), inputs: vec![api] })
}
