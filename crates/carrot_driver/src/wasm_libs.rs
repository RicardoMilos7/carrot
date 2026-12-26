//! The C objects and archives a browser program links (`spec/wasm-browser.md`, WB8-WB10). `wasm-ld` would accept
//! several files that cannot work in the module Carrot builds, or name only a mangled symbol when they do not, so
//! this file reads the WebAssembly objects first: what they are, what they define, and what the ones the program
//! reaches still need.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};

/// The features a linked object may use: what every browser that runs a Carrot module has. Each needs no option of
/// the loader and no change to the module's memory or table.
const FEATURES: &[&str] = &[
    "bulk-memory",
    "bulk-memory-opt",
    "call-indirect-overlong",
    "extended-const",
    "multivalue",
    "mutable-globals",
    "nontrapping-fptoint",
    "reference-types",
    "sign-ext",
    "simd128",
];

/// The symbols `wasm-ld` defines itself.
const LINKER_SYMBOLS: &[&str] = &[
    "__stack_pointer",
    "__stack_low",
    "__stack_high",
    "__linear_memory",
    "__indirect_function_table",
    "__heap_base",
    "__heap_end",
    "__data_end",
    "__global_base",
    "__memory_base",
    "__table_base",
    "__dso_handle",
    "__wasm_first_page_end",
];

/// A function type: the value types of its parameters and results, as the binary format encodes them.
type Signature = (Vec<u8>, Vec<u8>);

/// One symbol of a relocatable object. Local symbols are not kept: no other object can see them.
#[derive(Debug, Clone, PartialEq)]
struct Symbol {
    name: String,
    /// The type of a function; `None` for data and the other kinds.
    signature: Option<Signature>,
    defined: bool,
    weak: bool,
    /// The host module an undefined symbol asks for by name (`import_module` in C).
    host: Option<String>,
}

/// One relocatable object: a file, or a member of an archive.
#[derive(Debug, Default)]
struct Object {
    symbols: Vec<Symbol>,
    features: BTreeSet<String>,
    /// Runs code before `main` (a C++ static initializer or `__attribute__((constructor))`).
    constructors: bool,
    threads: bool,
    exceptions: bool,
    memory64: bool,
}

/// A linked file: the objects in it, and whether each of them is linked even when nothing names it.
struct Library {
    path: PathBuf,
    archive: bool,
    /// Member name (empty for an object file) and object.
    objects: Vec<(String, Object)>,
}

impl Library {
    fn label(&self, member: usize) -> String {
        let name = &self.objects[member].0;
        if name.is_empty() { self.path.display().to_string() } else { format!("{}({name})", self.path.display()) }
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Reader<'a> {
        Reader { bytes, at: 0 }
    }

    fn done(&self) -> bool {
        self.at >= self.bytes.len()
    }

    fn byte(&mut self) -> Option<u8> {
        let byte = *self.bytes.get(self.at)?;
        self.at += 1;
        Some(byte)
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(len)?;
        let bytes = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(bytes)
    }

    fn leb(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    fn len(&mut self) -> Option<usize> {
        usize::try_from(self.leb()?).ok()
    }

    fn name(&mut self) -> Option<String> {
        let len = self.len()?;
        Some(String::from_utf8_lossy(self.take(len)?).into_owned())
    }

    /// The limits of a memory or table: their flags.
    fn limits(&mut self) -> Option<u64> {
        let flags = self.leb()?;
        self.leb()?;
        if flags & 1 != 0 {
            self.leb()?;
        }
        Some(flags)
    }
}

/// What `bytes` are when they are not a WebAssembly module.
fn foreign_format(bytes: &[u8]) -> &'static str {
    match bytes {
        [0x7f, b'E', b'L', b'F', ..] => "a native ELF object",
        [0xcf | 0xce, 0xfa, 0xed, 0xfe, ..] | [0xfe, 0xed, 0xfa, 0xcf | 0xce, ..] => "a native Mach-O object",
        [0xca, 0xfe, 0xba, 0xbe | 0xbf, ..] => "a native Mach-O universal file",
        [b'M', b'Z', ..] => "a native Windows executable or DLL",
        [0x64, 0x86, ..] | [0x64, 0xaa, ..] | [0x4c, 0x01, ..] => "a native COFF object",
        [b'B', b'C', 0xc0, 0xde, ..] => "LLVM bitcode; compile it without `-flto`",
        [] => "an empty file",
        _ => "not a WebAssembly object",
    }
}

const HOW: &str = "compile it with `clang --target=wasm32-unknown-unknown -ffreestanding -c`";

/// Reads a relocatable object, or says why the file is not one.
fn read_object(bytes: &[u8]) -> Result<Object, String> {
    let Some(body) = bytes.strip_prefix(b"\0asm") else {
        return Err(format!("it is {}; {HOW}", foreign_format(bytes)));
    };
    let Some(body) = body.strip_prefix(&[1, 0, 0, 0]) else {
        return Err("it is a WebAssembly component or an unknown version of the format; link a core object".to_string());
    };
    let mut object = Object::default();
    match read_sections(body, &mut object) {
        Some(true) => Ok(object),
        Some(false) => Err(format!(
            "it is a linked WebAssembly module, not a relocatable object, so the program cannot share its memory; {HOW}"
        )),
        None => Err("the WebAssembly object is damaged".to_string()),
    }
}

/// Fills `object`. The result says whether the module is relocatable; `None` is malformed input.
fn read_sections(body: &[u8], object: &mut Object) -> Option<bool> {
    struct Import {
        module: String,
        name: String,
        signature: Option<Signature>,
    }
    let mut reader = Reader::new(body);
    let mut types: Vec<Signature> = Vec::new();
    // Per index space (function, table, memory, global, tag), the imports in it: a symbol names an index.
    let mut imports: [Vec<Import>; 5] = Default::default();
    let mut functions: Vec<Option<Signature>> = Vec::new();
    let mut relocatable = false;
    while !reader.done() {
        let id = reader.byte()?;
        let len = reader.len()?;
        let mut section = Reader::new(reader.take(len)?);
        match id {
            0 => match section.name()?.as_str() {
                "dylink" | "dylink.0" => return Some(false),
                "target_features" => {
                    for _ in 0..section.len()? {
                        let prefix = section.byte()?;
                        let name = section.name()?;
                        // `-` records that the object must not be linked with the feature, not that it uses it.
                        if matches!(prefix, b'+' | b'=') {
                            object.features.insert(name);
                        }
                    }
                }
                "linking" => {
                    relocatable = true;
                    if section.leb()? != 2 {
                        return None;
                    }
                    while !section.done() {
                        let kind = section.byte()?;
                        let len = section.len()?;
                        let mut part = Reader::new(section.take(len)?);
                        match kind {
                            // Segment info: a thread-local segment needs an instance per thread.
                            5 => {
                                for _ in 0..part.len()? {
                                    part.name()?;
                                    part.leb()?;
                                    object.threads |= part.leb()? & 2 != 0;
                                }
                            }
                            6 => object.constructors |= part.len()? != 0,
                            8 => {
                                for _ in 0..part.len()? {
                                    let kind = part.byte()?;
                                    let flags = part.leb()?;
                                    let undefined = flags & 0x10 != 0;
                                    object.threads |= flags & 0x100 != 0;
                                    let mut symbol = Symbol {
                                        name: String::new(),
                                        signature: None,
                                        defined: !undefined,
                                        weak: flags & 1 != 0,
                                        host: None,
                                    };
                                    match kind {
                                        0 | 2 | 4 | 5 => {
                                            let space = match kind {
                                                0 => 0,
                                                2 => 3,
                                                4 => 4,
                                                _ => 1,
                                            };
                                            let index = part.len()?;
                                            let import = imports[space].get(index);
                                            let explicit = flags & 0x40 != 0;
                                            if !undefined || explicit {
                                                symbol.name = part.name()?;
                                            }
                                            if undefined {
                                                let import = import?;
                                                if symbol.name.is_empty() {
                                                    symbol.name.clone_from(&import.name);
                                                }
                                                if explicit || import.module != "env" {
                                                    symbol.host = Some(format!("{}.{}", import.module, import.name));
                                                }
                                            }
                                            if kind == 0 {
                                                symbol.signature = match import {
                                                    Some(import) => import.signature.clone(),
                                                    None => functions.get(index - imports[0].len())?.clone(),
                                                };
                                            }
                                            object.exceptions |= kind == 4;
                                        }
                                        1 => {
                                            symbol.name = part.name()?;
                                            if !undefined {
                                                part.leb()?;
                                                part.leb()?;
                                                part.leb()?;
                                            }
                                        }
                                        3 => {
                                            part.leb()?;
                                            continue;
                                        }
                                        _ => return None,
                                    }
                                    if flags & 2 == 0 {
                                        object.symbols.push(symbol);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            },
            1 => {
                for _ in 0..section.len()? {
                    if section.byte()? != 0x60 {
                        return None;
                    }
                    let params = section.len()?;
                    let params = section.take(params)?.to_vec();
                    let results = section.len()?;
                    types.push((params, section.take(results)?.to_vec()));
                }
            }
            2 => {
                for _ in 0..section.len()? {
                    let module = section.name()?;
                    let name = section.name()?;
                    let mut signature = None;
                    let space = section.byte()?;
                    match space {
                        0 => signature = Some(types.get(section.len()?)?.clone()),
                        1 => {
                            section.byte()?;
                            section.limits()?;
                        }
                        2 => {
                            let flags = section.limits()?;
                            object.threads |= flags & 2 != 0;
                            object.memory64 |= flags & 4 != 0;
                        }
                        3 => {
                            section.take(2)?;
                        }
                        4 => {
                            section.byte()?;
                            section.leb()?;
                            object.exceptions = true;
                        }
                        _ => return None,
                    }
                    imports[usize::from(space)].push(Import { module, name, signature });
                }
            }
            3 => {
                for _ in 0..section.len()? {
                    functions.push(Some(types.get(section.len()?)?.clone()));
                }
            }
            13 => object.exceptions = true,
            _ => {}
        }
    }
    Some(relocatable)
}

/// The members of a `!<arch>` archive, without its symbol tables.
fn read_archive(bytes: &[u8]) -> Result<Vec<(String, &[u8])>, String> {
    if bytes.starts_with(b"!<thin>\n") {
        return Err("it is a thin archive, which only names its members; write a full one with `llvm-ar rc`".into());
    }
    let damaged = || "the archive is damaged".to_string();
    let mut members = Vec::new();
    let mut long_names: &[u8] = &[];
    let mut at = 8;
    while at + 60 <= bytes.len() {
        let header = &bytes[at..at + 60];
        let text = |range: std::ops::Range<usize>| String::from_utf8_lossy(&header[range]).trim_end().to_string();
        let size: usize = text(48..58).parse().map_err(|_| damaged())?;
        let start = at + 60;
        let mut data = bytes.get(start..start.saturating_add(size)).ok_or_else(damaged)?;
        at = start + size + size % 2;
        let raw = text(0..16);
        let name = if raw == "//" {
            long_names = data;
            continue;
        } else if raw == "/" || raw == "/SYM64/" {
            continue;
        } else if let Some(len) = raw.strip_prefix("#1/") {
            // BSD: the name is the first bytes of the member.
            let len: usize = len.parse().map_err(|_| damaged())?;
            let name = data.get(..len).ok_or_else(damaged)?;
            data = &data[len..];
            String::from_utf8_lossy(name).trim_end_matches('\0').to_string()
        } else if let Some(offset) = raw.strip_prefix('/') {
            let offset: usize = offset.parse().map_err(|_| damaged())?;
            let rest = long_names.get(offset..).ok_or_else(damaged)?;
            let end = rest.iter().position(|b| matches!(b, b'\n' | 0)).unwrap_or(rest.len());
            String::from_utf8_lossy(&rest[..end]).trim_end_matches('/').to_string()
        } else {
            raw.trim_end_matches('/').to_string()
        };
        if name.starts_with("__.SYMDEF") {
            continue;
        }
        members.push((name, data));
    }
    Ok(members)
}

fn read_library(path: &Path) -> Result<Library, String> {
    let fail = |why: String| format!("cannot link `{}` into a browser module: {why}", path.display());
    let bytes = std::fs::read(path).map_err(|e| fail(e.to_string()))?;
    let archive = bytes.starts_with(b"!<arch>\n") || bytes.starts_with(b"!<thin>\n");
    let mut objects = Vec::new();
    if archive {
        for (name, data) in read_archive(&bytes).map_err(fail)? {
            let object = read_object(data).map_err(|why| fail(format!("member `{name}`: {why}")))?;
            objects.push((name, object));
        }
    } else {
        objects.push((String::new(), read_object(&bytes).map_err(fail)?));
    }
    Ok(Library { path: path.to_path_buf(), archive, objects })
}

/// Checks that every file is a WebAssembly object or an archive of them, and collects the C symbols they define: the
/// ones the program may declare (WB8).
pub(crate) fn symbols(paths: &[String]) -> Result<BTreeSet<String>, String> {
    let mut defined = BTreeSet::new();
    for path in paths {
        for (_, object) in read_library(Path::new(path))?.objects {
            defined.extend(object.symbols.into_iter().filter(|symbol| symbol.defined).map(|symbol| symbol.name));
        }
    }
    Ok(defined)
}

fn show_signature((params, results): &Signature) -> String {
    let name = |ty: &u8| match ty {
        0x7f => "i32",
        0x7e => "i64",
        0x7d => "f32",
        0x7c => "f64",
        0x7b => "v128",
        _ => "a reference",
    };
    let list = |types: &[u8]| types.iter().map(name).collect::<Vec<_>>().join(", ");
    format!("({}) -> ({})", list(params), list(results))
}

/// Why nothing defines `name`, when the name says so.
fn missing(name: &str) -> String {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| name.starts_with(prefix));
    if starts(&["pthread_", "__wasm_init_tls", "__tls_", "__cxa_thread_atexit", "emscripten_futex"]) {
        return "threads are not available in a browser module; build the library without them".to_string();
    }
    let exceptions = ["__cxa_throw", "__cxa_begin_catch", "__cxa_allocate_exception", "_Unwind_", "__gxx_", "__cpp_"];
    if starts(&exceptions) || name == "__c_longjmp" {
        return "C++ exceptions are not available in a browser module; compile with `-fno-exceptions`".to_string();
    }
    if starts(&["_Znw", "_Zna", "_Zdl", "_Zda", "__cxa_", "_ZSt", "_ZNSt", "_ZTVN10__cxxabiv1"]) {
        return "it belongs to the C++ runtime, which is not linked; define it, or compile with \
                `-fno-exceptions -fno-rtti -fno-threadsafe-statics`"
            .to_string();
    }
    "no linked file defines it, and there is no C library in a browser module; link a file that does".to_string()
}

/// Checks everything the link needs before `wasm-ld` runs: `program` are Carrot's own objects and archives, `paths`
/// the C files. Archive members that nothing names are not linked, so they are not checked (WB9).
pub(crate) fn check(program: &[PathBuf], paths: &[String]) -> Result<(), String> {
    let mut libraries = Vec::new();
    for path in program {
        libraries.push(read_library(path)?);
    }
    let ours = libraries.len();
    for path in paths {
        libraries.push(read_library(Path::new(path))?);
    }
    let errors = resolve(&libraries, ours);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!("the C code cannot be linked into the browser module:\n  - {}", errors.join("\n  - ")))
    }
}

fn resolve(libraries: &[Library], ours: usize) -> Vec<String> {
    // The archive members that define each symbol, in the order of the command line, as the linker searches them.
    let mut members: HashMap<&str, (usize, usize)> = HashMap::new();
    let mut pending = VecDeque::new();
    for (l, library) in libraries.iter().enumerate() {
        for (m, (_, object)) in library.objects.iter().enumerate() {
            if library.archive {
                for symbol in object.symbols.iter().filter(|s| s.defined) {
                    members.entry(&symbol.name).or_insert((l, m));
                }
            } else {
                pending.push_back((l, m));
            }
        }
    }
    let mut errors = Vec::new();
    let mut linked: BTreeSet<(usize, usize)> = pending.iter().copied().collect();
    let mut defined: HashMap<&str, ((usize, usize), &Symbol)> = HashMap::new();
    let mut uses: Vec<((usize, usize), &Symbol)> = Vec::new();
    let label = |(l, m): (usize, usize)| {
        if l < ours { "the Carrot program".to_string() } else { format!("`{}`", libraries[l].label(m)) }
    };
    loop {
        while let Some(at) = pending.pop_front() {
            let object = &libraries[at.0].objects[at.1].1;
            if at.0 >= ours {
                unsupported(object, &label(at), &mut errors);
            }
            for symbol in &object.symbols {
                if !symbol.defined {
                    uses.push((at, symbol));
                    continue;
                }
                match defined.get(symbol.name.as_str()) {
                    Some((other, first)) if !first.weak && !symbol.weak => {
                        if other.0 >= ours || at.0 >= ours {
                            errors.push(format!(
                                "`{}` is defined by {} and by {}; keep one",
                                symbol.name,
                                label(*other),
                                label(at)
                            ));
                        }
                    }
                    Some((_, first)) if !first.weak => {}
                    _ => {
                        defined.insert(&symbol.name, (at, symbol));
                    }
                }
            }
        }
        // An archive member is linked when a symbol is still missing and the member defines it.
        for (_, symbol) in &uses {
            if symbol.host.is_none()
                && !symbol.weak
                && !defined.contains_key(symbol.name.as_str())
                && let Some(at) = members.get(symbol.name.as_str())
                && linked.insert(*at)
            {
                pending.push_back(*at);
            }
        }
        if pending.is_empty() {
            break;
        }
    }
    let mut reported = BTreeSet::new();
    for (at, symbol) in uses {
        let library = at.0 >= ours;
        if let Some(host) = &symbol.host {
            if library && reported.insert(host) {
                errors.push(format!(
                    "{} imports `{host}` from the host; a browser module imports only Carrot's own host functions, so \
                     call JavaScript from Carrot (`use browser`) and pass the result to C",
                    label(at)
                ));
            }
            continue;
        }
        match defined.get(symbol.name.as_str()) {
            Some((owner, definition)) => {
                if let (Some(used), Some(given)) = (&symbol.signature, &definition.signature)
                    && used != given
                    && (library || owner.0 >= ours)
                {
                    errors.push(format!(
                        "`{}` has the WebAssembly type {} in {}, but {} uses it as {}; make the C declarations agree",
                        symbol.name,
                        show_signature(given),
                        label(*owner),
                        label(at),
                        show_signature(used)
                    ));
                }
            }
            None if symbol.weak || !library || LINKER_SYMBOLS.contains(&symbol.name.as_str()) => {}
            None => {
                if reported.insert(&symbol.name) {
                    errors.push(format!("{} needs `{}`: {}", label(at), symbol.name, missing(&symbol.name)));
                }
            }
        }
    }
    errors
}

/// Reports what the browser module cannot give `object`.
fn unsupported(object: &Object, label: &str, errors: &mut Vec<String>) {
    if object.memory64 {
        errors.push(format!("{label} is compiled for wasm64; browser modules are wasm32"));
    }
    if object.threads || object.features.contains("atomics") || object.features.contains("shared-mem") {
        errors.push(format!(
            "{label} needs threads or shared memory, which a browser module does not have; compile it without \
             `-pthread`, `-matomics`, and thread-local variables"
        ));
    }
    if object.exceptions || object.features.contains("exception-handling") {
        errors.push(format!(
            "{label} needs WebAssembly exceptions, which a browser module does not support; compile it with \
             `-fno-exceptions` and without `setjmp`"
        ));
    }
    if object.constructors {
        errors.push(format!(
            "{label} has static constructors, which nothing runs in a browser module; initialize the data in a \
             function that the program calls"
        ));
    }
    let known = ["atomics", "shared-mem", "exception-handling", "memory64"];
    for feature in &object.features {
        if !FEATURES.contains(&feature.as_str()) && !known.contains(&feature.as_str()) {
            errors.push(format!(
                "{label} uses the WebAssembly feature `{feature}`, which not every supported browser has; compile it \
                 with `-mno-{feature}`"
            ));
        }
    }
}

/// Checks the finished module: its imports are the host functions Carrot declares and nothing else.
pub(crate) fn check_imports(module: &Path) -> Result<(), String> {
    let bytes = std::fs::read(module).map_err(|e| format!("cannot read `{}`: {e}", module.display()))?;
    let imports = (|| {
        let mut reader = Reader::new(bytes.strip_prefix(b"\0asm\x01\0\0\0")?);
        while !reader.done() {
            let id = reader.byte()?;
            let len = reader.len()?;
            let mut section = Reader::new(reader.take(len)?);
            if id != 2 {
                continue;
            }
            let mut names = Vec::new();
            for _ in 0..section.len()? {
                names.push((section.name()?, section.name()?));
                // Only functions are expected; anything else ends the walk and is refused by its kind.
                if section.byte()? != 0 {
                    break;
                }
                section.leb()?;
            }
            return Some(names);
        }
        Some(Vec::new())
    })()
    .ok_or_else(|| format!("the linked module `{}` is damaged", module.display()))?;
    match imports.iter().find(|(module, _)| module != "carrot_host") {
        Some((from, name)) => {
            Err(format!("the linked module imports `{from}.{name}`, which no Carrot loader provides"))
        }
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(text: &str) -> Vec<u8> {
        let mut out = vec![text.len() as u8];
        out.extend(text.as_bytes());
        out
    }

    fn section(id: u8, body: Vec<u8>) -> Vec<u8> {
        assert!(body.len() < 0x4000);
        let mut out = vec![id, (body.len() & 0x7f) as u8 | 0x80, (body.len() >> 7) as u8];
        out.extend(body);
        out
    }

    /// An object with functions of type `(i32) -> (i32)`, or `(i64) -> (i32)` for a name in `wide`. `host` gives the
    /// module of each undefined function.
    fn object(defined: &[&str], undefined: &[(&str, &str)], wide: &[&str], extra: &[u8]) -> Vec<u8> {
        let ty = |name: &str| u8::from(wide.contains(&name));
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        out.extend(section(1, vec![2, 0x60, 1, 0x7f, 1, 0x7f, 0x60, 1, 0x7e, 1, 0x7f]));
        let mut imports = vec![undefined.len() as u8];
        for (host, name) in undefined {
            imports.extend(string(host));
            imports.extend(string(name));
            imports.extend([0, ty(name)]);
        }
        out.extend(section(2, imports));
        let mut functions = vec![defined.len() as u8];
        functions.extend(defined.iter().map(|name| ty(name)));
        out.extend(section(3, functions));
        let mut table = vec![(defined.len() + undefined.len()) as u8];
        for index in 0..undefined.len() {
            table.extend([0, 0x10, index as u8]);
        }
        for (i, name) in defined.iter().enumerate() {
            table.extend([0, 4, (undefined.len() + i) as u8]);
            table.extend(string(name));
        }
        let mut linking = string("linking");
        linking.extend([2, 8, table.len() as u8]);
        linking.extend(table);
        linking.extend(extra);
        out.extend(section(0, linking));
        out
    }

    fn features(names: &[&str]) -> Vec<u8> {
        let mut body = string("target_features");
        body.push(names.len() as u8);
        for name in names {
            body.push(b'+');
            body.extend(string(name));
        }
        section(0, body)
    }

    fn library(path: &str, archive: bool, objects: &[(&str, Vec<u8>)]) -> Library {
        Library {
            path: PathBuf::from(path),
            archive,
            objects: objects.iter().map(|(name, bytes)| (name.to_string(), read_object(bytes).unwrap())).collect(),
        }
    }

    fn errors(program: Vec<u8>, archive: bool, objects: &[(&str, Vec<u8>)]) -> String {
        resolve(&[library("program.o", false, &[("", program)]), library("c", archive, objects)], 1).join("\n")
    }

    #[test]
    fn archive_members_are_checked_only_when_the_program_reaches_them() {
        let calls = |name| object(&["carrot_start"], &[("env", name)], &[], &[]);
        let members = [
            ("a.o", object(&["twice"], &[("env", "helper")], &[], &[])),
            ("b.o", object(&["helper"], &[], &[], &[])),
            ("bad.o", object(&["reads"], &[("wasi_snapshot_preview1", "fd_read")], &[], &[6, 1, 1])),
        ];
        assert_eq!(errors(calls("twice"), true, &members), "");
        let found = errors(calls("reads"), true, &members);
        assert!(found.contains("`c(bad.o)` imports `wasi_snapshot_preview1.fd_read`"), "{found}");
        assert!(found.contains("static constructors"), "{found}");
        // An object file is always linked.
        assert!(errors(calls("twice"), false, &members).contains("fd_read"));
    }

    #[test]
    fn missing_symbols_types_and_duplicates_are_named() {
        let program = || object(&["carrot_start", "malloc"], &[("env", "twice")], &[], &[]);
        let one = |bytes| vec![("", bytes)];
        assert_eq!(errors(program(), false, &one(object(&["twice"], &[("env", "malloc")], &[], &[]))), "");
        for (missing, why) in [
            ("sinf", "no linked file defines it"),
            ("pthread_create", "threads are not available"),
            ("__cxa_throw", "-fno-exceptions"),
            ("_Znwm", "C++ runtime"),
        ] {
            let found = errors(program(), false, &one(object(&["twice"], &[("env", missing)], &[], &[])));
            assert!(found.contains(&format!("`c` needs `{missing}`")) && found.contains(why), "{found}");
        }
        let found = errors(program(), false, &one(object(&["twice"], &[], &["twice"], &[])));
        assert!(found.contains("(i64) -> (i32) in `c`, but the Carrot program uses it as (i32) -> (i32)"), "{found}");
        let found = errors(program(), false, &one(object(&["twice", "malloc"], &[], &[], &[])));
        assert!(found.contains("`malloc` is defined by the Carrot program and by `c`"), "{found}");
    }

    #[test]
    fn features_a_browser_module_lacks_are_refused() {
        let with = |names: &[&str]| {
            let mut bytes = object(&["twice"], &[], &[], &[]);
            bytes.extend(features(names));
            errors(object(&["carrot_start"], &[("env", "twice")], &[], &[]), false, &[("", bytes)])
        };
        assert_eq!(with(&["bulk-memory", "simd128", "sign-ext"]), "");
        assert!(with(&["atomics"]).contains("threads or shared memory"));
        assert!(with(&["exception-handling"]).contains("WebAssembly exceptions"));
        assert!(with(&["relaxed-simd"]).contains("-mno-relaxed-simd"));
    }

    #[test]
    fn other_file_formats_are_named() {
        let why = |bytes: &[u8]| read_object(bytes).unwrap_err();
        assert!(why(b"\x7fELF\x02").contains("a native ELF object"));
        assert!(why(&[0xcf, 0xfa, 0xed, 0xfe]).contains("Mach-O"));
        assert!(why(&[0x64, 0x86, 0, 0]).contains("COFF"));
        assert!(why(b"BC\xc0\xde").contains("bitcode"));
        assert!(why(b"\0asm\x0d\0\x01\0").contains("component"));
        assert!(why(b"\0asm\x01\0\0\0").contains("a linked WebAssembly module"));
        // Every prefix of an object is an error, not a panic.
        let whole = object(&["twice"], &[("env", "helper")], &[], &[]);
        for len in 0..whole.len() {
            assert!(read_object(&whole[..len]).is_err(), "{len}");
        }
    }

    #[test]
    fn archives_of_both_layouts_are_read() {
        let member = |name: &str, data: &[u8]| {
            let mut out = format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, 0, 644, data.len()).into_bytes();
            out.extend(data);
            if data.len() % 2 == 1 {
                out.push(b'\n');
            }
            out
        };
        let mut gnu = b"!<arch>\n".to_vec();
        gnu.extend(member("/", b"index"));
        gnu.extend(member("//", b"a_rather_long_member.o/\n"));
        gnu.extend(member("/0", b"one"));
        gnu.extend(member("short.o/", b"two"));
        let names =
            |bytes: &[u8]| read_archive(bytes).unwrap().into_iter().map(|(n, d)| (n, d.to_vec())).collect::<Vec<_>>();
        assert_eq!(
            names(&gnu),
            [("a_rather_long_member.o".to_string(), b"one".to_vec()), ("short.o".to_string(), b"two".to_vec())]
        );
        let mut bsd = b"!<arch>\n".to_vec();
        bsd.extend(member("#1/12", b"long_name.o\0one"));
        assert_eq!(names(&bsd), [("long_name.o".to_string(), b"one".to_vec())]);
        assert!(read_archive(b"!<thin>\n").unwrap_err().contains("thin"));
        bsd.truncate(bsd.len() - 3);
        assert!(read_archive(&bsd).is_err());
    }
}
