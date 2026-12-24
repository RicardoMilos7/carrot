//! Static projections of simple owned Python instance APIs.
use std::fmt::Write as _;
use std::path::Path;

use super::{
    BTreeMap, BTreeSet, Function, Origin, TokenKind, Ty, identifier, literal, parse_type, read_signature, signature,
    strip_comment, update_multiline,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Decorator {
    None,
    Getter,
    Setter,
    Unsupported,
}

pub(super) struct Class {
    name: String,
    constructor: Function,
    methods: BTreeMap<String, Function>,
    getters: BTreeMap<String, Function>,
    setters: BTreeMap<String, Function>,
    close: Option<Function>,
    context: Option<((u32, u32), (u32, u32))>,
    line: u32,
}

fn class_name(line: &str) -> Option<&str> {
    let line = strip_comment(line.trim_end()).trim_end().strip_suffix(':')?.strip_prefix("class ")?;
    let name = line.split_once('(').map_or(line, |(name, _)| name).trim();
    if !identifier(name)
        || !name.starts_with(|c: char| c.is_ascii_uppercase())
        || TokenKind::keyword(name).is_some()
        || matches!(name, "String" | "List" | "Map" | "Option" | "Module" | "Duration" | "Result" | "Self")
        || name.starts_with("Carrot")
        || name.starts_with("PyUnion")
    {
        return None;
    }
    Some(name)
}

fn method_signature(line: &str, known: &BTreeSet<String>) -> Result<Function, String> {
    let line = line.trim_start();
    let (begin, rest) = line.split_once('(').ok_or("missing instance parameter list")?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix("self").ok_or("only explicit instance methods beginning with self are projected")?;
    let rest = rest.trim_start();
    let rest = if let Some(after) = rest.strip_prefix(',') {
        after.trim_start()
    } else if rest.starts_with(')') {
        rest
    } else {
        return Err("unsupported instance receiver annotation".into());
    };
    let (prefix, name) = begin
        .strip_prefix("async def ")
        .map_or_else(|| ("def ", begin.strip_prefix("def ").unwrap_or(begin)), |n| ("async def ", n));
    let name = name.trim();
    let projected = if name == "__init__" { "carrot_constructor" } else { name };
    let mut result = signature(&format!("{prefix}{projected}({rest}"), known)?;
    result.python_name = name.to_owned();
    if result.coroutine {
        return Err("async instance methods require a persistent Python event-loop adapter".into());
    }
    Ok(result)
}

pub(super) fn parse(text: &str, known_records: &BTreeSet<String>) -> (BTreeMap<String, Class>, Vec<String>) {
    let lines = text.lines().collect::<Vec<_>>();
    let mut classes = BTreeMap::new();
    let mut declared = BTreeSet::new();
    let mut notes = Vec::new();
    let mut quotes = None;
    let mut decorated = false;
    for (i, line) in lines.iter().enumerate() {
        let began_in_literal = quotes.is_some();
        update_multiline(line, &mut quotes);
        if began_in_literal || quotes.is_some() {
            decorated = false;
            continue;
        }
        if line.starts_with('@') {
            decorated |= !matches!(line.trim_end(), "@final" | "@typing.final");
            continue;
        }
        if line.starts_with([' ', '\t']) || line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let decorated = std::mem::take(&mut decorated);
        let Some(name) = class_name(line) else { continue };
        if !declared.insert(name) {
            classes.remove(name);
            notes.push(format!("{name}: redefined live class is not projected"));
            continue;
        }
        if known_records.contains(name) || decorated {
            continue;
        }
        if classes.len() >= 64 {
            notes.push("live class projection is bounded to 64 classes per module".into());
            break;
        }
        if let Some(class) = class_body(&lines[i + 1..], name, i as u32 + 1, known_records, &mut notes) {
            classes.insert(name.to_owned(), class);
        }
    }
    (classes, notes)
}

fn class_body(
    lines: &[&str],
    name: &str,
    class_line: u32,
    known: &BTreeSet<String>,
    notes: &mut Vec<String>,
) -> Option<Class> {
    let mut constructor = None;
    let mut methods = BTreeMap::new();
    let mut getters = BTreeMap::new();
    let mut setters = BTreeMap::new();
    let mut context_enter = None;
    let mut context_exit = None;
    let mut decorated = Decorator::None;
    let mut quotes = None;
    let mut direct_indent = None;
    for (offset, line) in lines.iter().enumerate() {
        let began_in_literal = quotes.is_some();
        update_multiline(line, &mut quotes);
        if began_in_literal || quotes.is_some() {
            continue;
        }
        let declaration = strip_comment(line).trim_end();
        if declaration.is_empty() {
            continue;
        }
        let text = declaration.trim_start();
        let indent = declaration.len() - text.len();
        if indent == 0 || !declaration.starts_with(' ') {
            break;
        }
        let base = *direct_indent.get_or_insert(indent);
        if base != indent {
            continue;
        }
        if text.starts_with('@') {
            decorated = match (decorated, text) {
                (Decorator::None, "@property" | "@builtins.property") => Decorator::Getter,
                (Decorator::None, decorator)
                    if decorator.strip_prefix('@').and_then(|d| d.strip_suffix(".setter")).is_some_and(identifier) =>
                {
                    Decorator::Setter
                }
                _ => Decorator::Unsupported,
            };
            continue;
        }
        let decoration = std::mem::replace(&mut decorated, Decorator::None);
        let Some(head) = text.strip_prefix("def ").or_else(|| text.strip_prefix("async def ")) else {
            // Inline PEP 561 instance attributes can be read, but explicit setter
            // declarations are required before permitting writes through the bridge.
            if let Some((field, t)) = text.split_once(':') {
                let field = field.trim_end();
                let t = t.split_once('=').map_or(t, |(t, _)| t).trim();
                if identifier(field)
                    && TokenKind::keyword(field).is_none()
                    && let Ok(output) = parse_type(t, 0, known)
                    && !matches!(output, Ty::None)
                    && getters.len() < 64
                {
                    getters.entry(field.to_owned()).or_insert_with(|| Function {
                        name: field.to_owned(),
                        python_name: field.to_owned(),
                        constant: false,
                        args: Vec::new(),
                        output,
                        coroutine: false,
                        docs: Vec::new(),
                        line: class_line + offset as u32 + 1,
                        column: indent as u32 + 1,
                    });
                }
            }
            continue;
        };
        let Some((method, _)) = head.split_once('(') else { continue };
        let method = method.trim_end();
        if !identifier(method) && !matches!(method, "__init__" | "__enter__" | "__exit__") {
            continue;
        }
        let line = class_line + offset as u32 + 1;
        let column = indent as u32 + 5;
        if decoration == Decorator::None && text.starts_with("def ") {
            if method == "__enter__" {
                context_enter = Some((line, column));
                continue;
            }
            if method == "__exit__" {
                context_exit = Some((line, column));
                continue;
            }
        }
        if decoration == Decorator::Unsupported || methods.len() >= 64 || getters.len() >= 64 || setters.len() >= 64 {
            continue;
        }
        let f = match read_signature(lines, offset, |line| method_signature(line, known)) {
            Ok(mut f) => {
                f.line += class_line;
                f.column += indent as u32;
                f
            }
            Err(_) => continue,
        };
        if method == "__init__" && decoration == Decorator::None && matches!(f.output, Ty::None) {
            constructor = Some(f);
            continue;
        }
        if decoration == Decorator::Getter && f.args.is_empty() && !matches!(f.output, Ty::None) {
            getters.insert(method.to_owned(), f);
        } else if decoration == Decorator::Setter && f.args.len() == 1 && matches!(f.output, Ty::None) {
            setters.insert(method.to_owned(), f);
        } else if decoration == Decorator::None {
            methods.insert(method.to_owned(), f);
        }
    }
    let constructor = constructor?;
    setters.retain(|name, _| getters.contains_key(name));
    let close = methods
        .get("close")
        .is_some_and(|f| f.args.is_empty() && matches!(f.output, Ty::None))
        .then(|| methods.remove("close").unwrap());
    let mut reserved =
        BTreeSet::from(["open".to_owned(), "enter".to_owned(), "close".to_owned(), "set_timeout".to_owned()]);
    reserved.extend(getters.keys().map(|name| format!("get_{name}")));
    reserved.extend(setters.keys().map(|name| format!("set_{name}")));
    methods.retain(|name, _| {
        if reserved.contains(name) {
            notes.push(format!("{name}: class member collides with an owned-session operation"));
            false
        } else {
            true
        }
    });
    let context = context_enter.zip(context_exit);
    Some(Class { name: name.into(), constructor, methods, getters, setters, close, context, line: class_line })
}

pub(super) fn origins(of: &Class, file: &Path) -> Vec<Origin> {
    let source =
        |name: &str, line, column| Origin { item: format!("{}.{name}", of.name), path: file.to_owned(), line, column };
    let mut result = vec![
        Origin { item: of.name.clone(), path: file.to_owned(), line: of.line, column: 7 },
        source("open", of.constructor.line, of.constructor.column),
    ];
    if let Some(((line, column), _)) = of.context {
        result.push(source("enter", line, column));
    }
    if let Some(close) = &of.close {
        result.push(source("close", close.line, close.column));
    } else if let Some((_, (line, column))) = of.context {
        result.push(source("close", line, column));
    }
    result.extend(of.methods.iter().map(|(name, f)| source(name, f.line, f.column)));
    result.extend(of.getters.iter().map(|(name, f)| source(&format!("get_{name}"), f.line, f.column)));
    result.extend(of.setters.iter().map(|(name, f)| source(&format!("set_{name}"), f.line, f.column)));
    result
}

pub(super) fn collect_unions<'a>(of: &'a Class, into: &mut BTreeMap<String, &'a [Ty]>) {
    for f in std::iter::once(&of.constructor)
        .chain(of.methods.values())
        .chain(of.getters.values())
        .chain(of.setters.values())
    {
        super::unions::collect(&f.output, into);
        for p in &f.args {
            super::unions::collect(&p.t, into);
        }
    }
}

struct Arguments {
    rust: String,
    initializer: String,
    call: String,
    python: String,
}

fn arguments(out: &mut String, entry: &str, f: &Function) -> Arguments {
    let mut fields = String::new();
    let mut parameters = Vec::new();
    let mut wire = Vec::new();
    let mut converted = Vec::new();
    let first_default = f.args.iter().rposition(|p| p.default.is_none()).map_or(0, |i| i + 1);
    for (i, p) in f.args.iter().enumerate() {
        let name = &p.name;
        let ty = p.t.ct();
        let _ = writeln!(fields, "    {name}: {ty},");
        let extra = if i >= first_default { format!(" = {}", p.default.as_ref().unwrap()) } else { String::new() };
        parameters.push(format!("{name}: {ty}{extra}"));
        wire.push(name.as_str());
        let keyword = if p.positional { String::new() } else { format!("{name}=") };
        converted.push(format!("{keyword}convert({}, {name}, False)", p.t.py()));
    }
    let _ = writeln!(out, "\npriv struct {entry}: Serialize {{\n{fields}}}");
    Arguments {
        rust: parameters.join(", "),
        initializer: format!("{entry} {{ {} }}", wire.join(", ")),
        call: converted.join(", "),
        python: wire.join(", "),
    }
}

pub(super) fn emit(all: &BTreeMap<String, Class>, carrot: &mut String, python: &mut String) {
    if all.is_empty() {
        return;
    }
    let mut registrations = Vec::new();
    for (i, c) in all.values().enumerate() {
        let class = &c.name;
        let class_value = literal(class);
        let constructor_type = format!("CarrotPyConstruct{i}");
        let mut definitions = String::new();
        let ctor = arguments(carrot, &constructor_type, &c.constructor);
        let _ = writeln!(
            definitions,
            "\n/// An owned Python instance. Values cross the bridge; this handle does not.\nstruct {class} {{\n    priv session: CarrotPythonSession,\n    priv timeout: Duration,\n}}\n\n{class} {{"
        );
        for (factory, context) in [("open", false), ("enter", true)] {
            if context && c.context.is_none() {
                continue;
            }
            let key = format!("carrot_new_{i}_{factory}");
            let mode = if context {
                "context"
            } else if c.close.is_some() {
                "close"
            } else {
                "none"
            };
            let _ = writeln!(
                python,
                "\ndef {key}({}):\n    return _session_open({class_value}, {}, lambda: _session_class({class_value})({}))",
                ctor.python,
                literal(mode),
                ctor.call
            );
            let comments = if context {
                "Construct and enter the Python context. Explicit close runs its exit hook."
            } else {
                "Construct an isolated, owned Python instance."
            };
            let _ = writeln!(definitions, "    /// {comments}");
            for comment in &c.constructor.docs {
                let _ = writeln!(definitions, "    /// {comment}");
            }
            let _ = writeln!(
                definitions,
                "    fn {factory}({}): Result<{class}> {{\n        let timeout = Module.distribution_timeout()?\n        let mut session = distribution()?.start_session()?\n        session.invoke<{constructor_type}, bool>(\"{key}\", {}, timeout)?\n        Result.Ok({class} {{ session, timeout }})\n    }}",
                ctor.rust, ctor.initializer
            );
            registrations.push(key);
        }
        for (j, (prefix, kind, name, f)) in c
            .methods
            .iter()
            .map(|(n, f)| ("", 0, n, f))
            .chain(c.getters.iter().map(|(n, f)| ("get_", 1, n, f)))
            .chain(c.setters.iter().map(|(n, f)| ("set_", 2, n, f)))
            .enumerate()
        {
            let item = &f.python_name;
            let name = format!("{prefix}{name}");
            let entry = format!("CarrotPyObjectArgs{i}M{j}");
            let key = format!("carrot_class_{i}_member_{j}");
            let a = arguments(carrot, &entry, f);
            let wire_result = if matches!(f.output, Ty::None) { "bool".to_owned() } else { f.output.ct() };
            let args = if a.rust.is_empty() { String::new() } else { format!(", {}", a.rust) };
            for comment in &f.docs {
                let _ = writeln!(definitions, "    /// {comment}");
            }
            let _ = writeln!(definitions, "    fn {name}(&mut self{args}): Result<{}> {{", f.output.ct());
            let _ = write!(
                definitions,
                "        self.session.invoke<{entry}, {wire_result}>(\"{key}\", {}, self.timeout)",
                a.initializer
            );
            if matches!(f.output, Ty::None) {
                definitions.push_str("?\n        Result.Ok(())");
            }
            definitions.push_str("\n    }\n");
            let _ = writeln!(python, "\ndef {key}({}):", a.python);
            let _ = writeln!(python, "    obj = _session_object({class_value})");
            match kind {
                1 => {
                    let _ = writeln!(python, "    value = getattr(obj, {})", literal(item));
                }
                2 => {
                    let p = &f.args[0];
                    let _ = writeln!(
                        python,
                        "    setattr(obj, {}, convert({}, {}, False))\n    value = None",
                        literal(item),
                        p.t.py(),
                        p.name
                    );
                }
                _ => {
                    let _ = writeln!(python, "    value = getattr(obj, {})({})", literal(item), a.call);
                }
            }
            let _ = writeln!(python, "    return convert({}, value, True)", f.output.py());
            registrations.push(key);
        }
        definitions.push_str("    /// Set the deadline for later methods and properties. A timed-out worker closes permanently.\n    fn set_timeout(&mut self, timeout: Duration) {\n        self.timeout = timeout\n    }\n");
        definitions.push_str("    /// Dispose once and close the worker. Calls after closing fail.\n    fn close(&mut self): Result<()> {\n        self.session.close()\n    }\n}\n");
        carrot.push_str(&definitions);
    }

    python.push_str("\n_session_operations = {\n    'close': _session_close,\n");
    for key in registrations {
        let _ = writeln!(python, "    {}: {key},", literal(&key));
    }
    python.push_str("}\n\ndef carrot_session_dispatch(operation, arguments):\n    adapter = _session_operations.get(operation)\n    if adapter is None:\n        raise _CarrotMissingCallable('unknown pinned session operation')\n    return adapter(**arguments)\n");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_own_method_property_context_and_close_origins() {
        let source = "class Counter(Base):
    def __init__(self): ...
class Wrapped:
    def __init__(self, value: str, /): ...
class Live:
    def __init__(self, seed: int) -> None: ...
    @property
    def value(self) -> int: ...
    @value.setter
    def value(self, next_value: int) -> None: ...
    async def skipped(self) -> int: ...
    def increment(self, by: int=1) -> int: ...
    def __enter__(self) -> Live: ...
    def __exit__(self, t, e, tb) -> None: ...
";
        let (classes, _) = parse(source, &BTreeSet::new());
        assert_eq!(classes.keys().map(String::as_str).collect::<Vec<_>>(), ["Live"]);
        let live = &classes["Live"];
        assert!(live.methods.contains_key("increment"));
        assert!(!live.methods.contains_key("skipped"));
        let positions = origins(live, Path::new("types.pyi"))
            .into_iter()
            .map(|o| (o.item, (o.line, o.column)))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(positions["Live.get_value"], (8, 9));
        assert_eq!(positions["Live.set_value"], (10, 9));
        assert_eq!(positions["Live.enter"], (13, 9));
        assert_eq!(positions["Live.close"], (14, 9));
    }
}
