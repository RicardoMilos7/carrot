//! One copy of identical code in an optimized archive (`spec/ctlib.md`, CL14).
//!
//! A generic function is compiled once per instance, and many instances come out the same: `List<Card>.push` and
//! `List<Row>.push` differ in nothing when the two types have the same layout and the same drop. Glue is made again in
//! every codegen unit that needs it. LLVM would optimize and write each copy, which is most of what a build of a large
//! library spends its time on, so the copies go before the optimizer runs:
//!
//! 1. Every unit of the archive is lowered. [`bodies`] reads its functions from the module's text, which spells out
//!    everything LLVM knows about them: types, flags, attributes, and constants. Names that mean nothing outside a
//!    function are numbered, and what it refers to (other functions, constants) is kept apart.
//! 2. [`plan`] finds the functions that are the same. Two are when their text is and what they refer to is the same in
//!    turn, so it starts from the functions with equal texts and separates those whose references differ until nothing
//!    changes. Recursive functions need no special case.
//! 3. [`apply`] rewrites a unit. A function another object can name keeps its symbol and becomes a jump to the one that
//!    is compiled, and calls inside the archive go there directly. A local one is gone.
//!
//! The compiled one of several named functions is always the one whose name sorts first. Two archives can hold the same
//! instance, and the linker keeps either (`split::separate_functions`): with one order for all of them, a jump in one
//! archive can never lead back to its own function through another.
//!
//! A panic backtrace names the function that was compiled, which can be another instance of the same generic function.
//! That is why an unoptimized archive keeps every copy.

use std::collections::HashMap;
use std::fmt::Write as _;

use carrot_sha256::Sha256;
use inkwell::GlobalVisibility;
use inkwell::llvm_sys::core::*;
use inkwell::llvm_sys::{LLVMAttributeFunctionIndex, LLVMAttributeReturnIndex, LLVMOpcode, LLVMTailCallKind};
use inkwell::module::{Linkage, Module};
use inkwell::values::{AsValueRef, FunctionValue};

use crate::LibraryCode;
use crate::legalize::copy_attributes;

/// A function of fewer instructions is left alone: the inliner copies it into its callers, which it could not do from
/// another unit. This is about the size LLVM inlines without a reason of its own.
const MIN_INSTRUCTIONS: usize = 40;

/// Whether the units of an archive built with `opts` share identical functions.
pub(crate) fn enabled(opts: &crate::Options) -> bool {
    // WebAssembly has no jump to a function outside of its tail-call extension.
    matches!(opts.library_code, LibraryCode::Build { .. })
        && opts.opt_level.optimized()
        && !carrot_tir::target::current().is_wasm()
}

/// A function a unit defines, as [`plan`] compares it.
#[derive(Debug)]
pub(crate) struct Body {
    name: String,
    /// Whether the function is the unit's own, with a name that means nothing outside of it.
    local: bool,
    instructions: usize,
    /// The hash of its text without names.
    text: [u8; 32],
    /// The functions and variables the text refers to, in order.
    refs: Vec<String>,
}

// --- Reading a module ------------------------------------------------------------------------------------------------

/// What the numbered and named entries of a module's text mean, by their spelling there (`#3`, `!12`, `%text`,
/// `@str.1`).
struct Entries<'a> {
    /// Attribute groups, metadata, and named types.
    text: HashMap<&'a str, &'a str>,
    /// Private constants, which every unit has its own copy of.
    constants: HashMap<&'a str, &'a str>,
}

/// The functions the module printed as `text` defines, except its copies of other units' functions.
pub(crate) fn bodies(text: &str) -> Vec<Body> {
    let mut entries = Entries { text: HashMap::new(), constants: HashMap::new() };
    let mut functions = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let line = &text[at..text[at..].find('\n').map_or(text.len(), |n| at + n)];
        if line.starts_with("define ") {
            let end = text[at..].find("\n}").map_or(text.len(), |n| at + n);
            functions.push(&text[at..end]);
            at = (end + 2).min(text.len());
            continue;
        }
        at += line.len() + 1;
        match line.as_bytes().first() {
            Some(b'@') => {
                let (name, value) = line.split_at(symbol_end(line, 0));
                let is = |word: &str| value.split(' ').take_while(|w| *w != "global").any(|w| w == word);
                if (is("private") || is("internal")) && is("constant") {
                    entries.constants.insert(name, value);
                }
            }
            Some(b'%' | b'!') => {
                if let Some((name, value)) = line.split_once(" = ") {
                    entries.text.insert(name, value);
                }
            }
            Some(b'a') => {
                if let Some((name, value)) = line.strip_prefix("attributes ").and_then(|l| l.split_once(" = ")) {
                    entries.text.insert(name, value);
                }
            }
            _ => {}
        }
    }
    functions.into_iter().filter_map(|f| body(f, &entries)).collect()
}

/// The words before a function's return type that say how it is linked, not what it does.
const LINKAGE: [&str; 7] = ["internal", "private", "external", "weak_odr", "linkonce_odr", "hidden", "dso_local"];

fn body<'a>(text: &'a str, entries: &'a Entries<'a>) -> Option<Body> {
    let (header, code) = text.split_once('\n')?;
    let mut header = header.strip_prefix("define ")?;
    let mut local = false;
    while let Some((word, rest)) = header.split_once(' ')
        && LINKAGE.contains(&word)
    {
        local |= matches!(word, "internal" | "private");
        header = rest;
    }
    if header.starts_with("available_externally ") || code.contains("blockaddress(") {
        return None;
    }
    let name_at = name_start(header)?;
    let name_end = symbol_end(header, name_at);
    let after = header[name_end..].replace(" local_unnamed_addr", "").replace(" unnamed_addr", "");
    if after.contains(", ...)") || after.contains("(...)") {
        return None;
    }
    let mut out = Normalized { entries, locals: HashMap::new(), refs: Vec::new(), text: String::new() };
    out.add(&header[..name_at]);
    out.add(&after);
    let mut instructions = 0;
    for line in code.lines().filter(|l| !l.is_empty()) {
        out.text.push('\n');
        if line.starts_with(' ') {
            instructions += 1;
            out.add(line);
        } else {
            // A label: `name:`, which the code refers to as `%name`.
            let end = if line.starts_with('"') { quoted_end(line, 0) } else { line.find(':')? };
            out.local(&line[..end]);
        }
    }
    let mut hash = Sha256::new();
    hash.update(out.text.as_bytes());
    let name = unquoted(&header[name_at..name_end]);
    Some(Body { name, local, instructions, text: hash.finish(), refs: out.refs })
}

/// The place of the `@` of the function a `define` line names: the first one outside quotes.
fn name_start(header: &str) -> Option<usize> {
    let mut at = 0;
    loop {
        match *header.as_bytes().get(at)? {
            b'"' => at = quoted_end(header, at),
            b'@' => return Some(at),
            _ => at += 1,
        }
    }
}

/// Where the quoted text that starts at `at` ends. LLVM writes a quote inside one as `\22`.
fn quoted_end(text: &str, at: usize) -> usize {
    text[at + 1..].find('"').map_or(text.len(), |n| at + n + 2)
}

/// Where the name after the sigil at `at` ends.
fn symbol_end(text: &str, at: usize) -> usize {
    if text.as_bytes().get(at + 1) == Some(&b'"') {
        return quoted_end(text, at + 1);
    }
    let part = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'$' | b'.' | b'_');
    at + 1 + text.as_bytes()[at + 1..].iter().take_while(|b| part(b)).count()
}

/// The symbol a spelling such as `@"carrot.std.list.List<i64>.push"` stands for.
fn unquoted(spelling: &str) -> String {
    let name = &spelling[1..];
    let Some(name) = name.strip_prefix('"').and_then(|n| n.strip_suffix('"')) else { return name.to_string() };
    let mut out = Vec::with_capacity(name.len());
    let mut rest = name.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        let escaped = (byte == b'\\')
            .then(|| tail.get(..2).and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()))
            .flatten();
        match escaped {
            Some(byte) => {
                out.push(byte);
                rest = &tail[2..];
            }
            None => {
                out.push(byte);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A function's text with every name replaced by what it stands for.
struct Normalized<'a> {
    entries: &'a Entries<'a>,
    /// The number of each value and label of the function, by its name without the sigil.
    locals: HashMap<&'a str, usize>,
    refs: Vec<String>,
    text: String,
}

impl<'a> Normalized<'a> {
    fn local(&mut self, name: &'a str) {
        let next = self.locals.len();
        let number = *self.locals.entry(name).or_insert(next);
        let _ = write!(self.text, "%{number}");
    }

    fn add(&mut self, line: &'a str) {
        let bytes = line.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            let start = at;
            match bytes[at] {
                b'"' => {
                    at = quoted_end(line, at);
                    self.text.push_str(&line[start..at]);
                }
                // A comment: the blocks that lead to a label.
                b';' => return,
                b'@' | b'%' | b'#' | b'!' => {
                    at = symbol_end(line, at);
                    let name = &line[start..at];
                    if let Some(&constant) = self.entries.constants.get(name) {
                        self.text.push('@');
                        self.add(constant);
                    } else if name.starts_with('@') {
                        self.text.push('@');
                        self.refs.push(unquoted(name));
                    } else if let Some(&entry) = self.entries.text.get(name) {
                        self.text.push_str(&name[..1]);
                        // A type that holds itself would never end: its name says enough.
                        if entry.contains(name) { self.text.push_str(name) } else { self.add(entry) }
                    } else if let Some(local) = name.strip_prefix('%') {
                        self.local(local);
                    } else {
                        self.text.push_str(name);
                    }
                }
                _ => {
                    at += bytes[at..]
                        .iter()
                        .take_while(|b| !matches!(b, b'"' | b';' | b'@' | b'%' | b'#' | b'!'))
                        .count();
                    self.text.push_str(&line[start..at]);
                }
            }
        }
    }
}

// --- Finding what is the same ----------------------------------------------------------------------------------------

/// Which functions of an archive are compiled for others.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    /// The compiled function for each named one that is not, by symbol.
    named: HashMap<String, String>,
    /// For each unit, the symbol of the compiled function for each local one that is not.
    local: Vec<HashMap<String, String>>,
    /// For each unit, the symbol that each local function compiled for others gets.
    published: Vec<HashMap<String, String>>,
}

impl Shared {
    /// How many functions are not compiled.
    pub(crate) fn count(&self) -> usize {
        self.named.len() + self.local.iter().map(HashMap::len).sum::<usize>()
    }

    /// The function compiled for the named function `name`, if that is another one.
    pub(crate) fn compiled_for(&self, name: &str) -> Option<&str> {
        self.named.get(name).map(String::as_str)
    }
}

/// Finds the functions of `units`, the units of one archive, that are the same. `prefix` starts the names the archive
/// gives its own symbols.
pub(crate) fn plan(units: &[Vec<Body>], prefix: &str) -> Shared {
    let functions: Vec<(usize, &Body)> =
        units.iter().enumerate().flat_map(|(unit, bodies)| bodies.iter().map(move |b| (unit, b))).collect();
    let mut places: HashMap<(Option<usize>, &str), usize> = HashMap::new();
    for (i, (unit, body)) in functions.iter().enumerate() {
        places.insert((body.local.then_some(*unit), &body.name), i);
    }
    // What a function refers to: another of these, or a symbol that means the same everywhere.
    enum Target {
        Function(usize),
        Symbol(usize),
    }
    let mut symbols: HashMap<&str, usize> = HashMap::new();
    let targets: Vec<Vec<Target>> = functions
        .iter()
        .map(|(unit, body)| {
            let refs = body.refs.iter().map(|name| {
                let place = places.get(&(Some(*unit), name.as_str())).or_else(|| places.get(&(None, name.as_str())));
                match place {
                    Some(&i) => Target::Function(i),
                    None => {
                        let next = symbols.len();
                        Target::Symbol(*symbols.entry(name).or_insert(next))
                    }
                }
            });
            refs.collect()
        })
        .collect();

    let mut ids = HashMap::new();
    let mut classes: Vec<usize> = functions
        .iter()
        .map(|(_, body)| {
            let next = ids.len();
            *ids.entry(body.text).or_insert(next)
        })
        .collect();
    let mut count = ids.len();
    loop {
        let mut ids: HashMap<(usize, Vec<(bool, usize)>), usize> = HashMap::new();
        let next: Vec<usize> = targets
            .iter()
            .zip(&classes)
            .map(|(targets, &class)| {
                let refs = targets.iter().map(|target| match target {
                    Target::Function(i) => (true, classes[*i]),
                    Target::Symbol(i) => (false, *i),
                });
                let next = ids.len();
                *ids.entry((class, refs.collect())).or_insert(next)
            })
            .collect();
        let found = ids.len();
        classes = next;
        if found == count {
            break;
        }
        count = found;
    }

    let mut groups: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (i, (_, body)) in functions.iter().enumerate() {
        // The runtime's functions and the C callbacks are linked by rules of their own.
        if body.instructions >= MIN_INSTRUCTIONS && (body.local || body.name.starts_with("carrot.")) {
            groups[classes[i]].push(i);
        }
    }
    let mut shared = Shared {
        named: HashMap::new(),
        local: vec![HashMap::new(); units.len()],
        published: vec![HashMap::new(); units.len()],
    };
    let mut made = 0;
    for group in groups.iter().filter(|g| g.len() > 1) {
        let first = group.iter().map(|&i| functions[i].1).filter(|b| !b.local).map(|b| b.name.as_str()).min();
        let symbol = match first {
            Some(name) => name.to_string(),
            None => {
                let (unit, body) = functions[group[0]];
                made += 1;
                let symbol = format!("{prefix}.shared.{made}");
                shared.published[unit].insert(body.name.clone(), symbol.clone());
                symbol
            }
        };
        for &i in if first.is_some() { &group[..] } else { &group[1..] } {
            let (unit, body) = functions[i];
            if body.local {
                shared.local[unit].insert(body.name.clone(), symbol.clone());
            } else if body.name != symbol {
                shared.named.insert(body.name.clone(), symbol.clone());
            }
        }
    }
    shared
}

// --- Rewriting a module ----------------------------------------------------------------------------------------------

/// Leaves out of `module`, unit `unit` of the archive, the functions compiled elsewhere.
pub(crate) fn apply(module: &Module<'_>, shared: &Shared, unit: usize) {
    for (name, symbol) in &shared.published[unit] {
        if let Some(function) = module.get_function(name) {
            function.as_global_value().set_name(symbol);
            function.set_linkage(Linkage::External);
            function.as_global_value().set_visibility(GlobalVisibility::Hidden);
        }
    }
    for (name, symbol) in &shared.local[unit] {
        let Some(function) = module.get_function(name) else { continue };
        let compiled = declared(module, symbol, function);
        function.replace_all_uses_with(compiled);
        // SAFETY: nothing refers to the function any more, and no reference to it is kept.
        unsafe { function.delete() };
    }
    let named: Vec<(FunctionValue<'_>, &str)> = module
        .get_functions()
        .filter(|f| f.get_linkage() != Linkage::AvailableExternally)
        .filter_map(|f| Some((f, shared.compiled_for(f.get_name().to_str().ok()?)?)))
        .collect();
    for (function, symbol) in named {
        let compiled = declared(module, symbol, function);
        call_directly(function, compiled);
        if function.count_basic_blocks() > 0 {
            jump(module, function, compiled);
        }
    }
}

/// The function `symbol` of `module`, declared as `like` is when the module does not have it.
fn declared<'ctx>(module: &Module<'ctx>, symbol: &str, like: FunctionValue<'ctx>) -> FunctionValue<'ctx> {
    module.get_function(symbol).unwrap_or_else(|| {
        let function = module.add_function(symbol, like.get_type(), Some(Linkage::External));
        function.set_call_conventions(like.get_call_conventions());
        copy_function_attributes(like, function);
        function
    })
}

fn copy_function_attributes(from: FunctionValue<'_>, to: FunctionValue<'_>) {
    let params = 1..=from.count_params();
    for index in [LLVMAttributeFunctionIndex, LLVMAttributeReturnIndex].into_iter().chain(params) {
        // SAFETY: both are live functions of one type in one context, so the index is one of each.
        unsafe { copy_attributes(from.as_value_ref(), index, to.as_value_ref(), index) };
    }
}

/// Makes every call of `function` a call of `compiled`. Where its address is taken it stays the one it is.
fn call_directly(function: FunctionValue<'_>, compiled: FunctionValue<'_>) {
    // SAFETY: every user of a live function is a live value, and the callee is the last operand of a call.
    unsafe {
        let function = function.as_value_ref();
        let mut use_ = LLVMGetFirstUse(function);
        let mut calls = Vec::new();
        while !use_.is_null() {
            let user = LLVMGetUser(use_);
            if !LLVMIsACallInst(user).is_null() && LLVMGetCalledValue(user) == function && !calls.contains(&user) {
                calls.push(user);
            }
            use_ = LLVMGetNextUse(use_);
        }
        for call in calls {
            LLVMSetOperand(call, LLVMGetNumOperands(call) as u32 - 1, compiled.as_value_ref());
        }
    }
}

/// Replaces the body of `function` with a jump to `compiled`.
fn jump<'ctx>(module: &Module<'ctx>, function: FunctionValue<'ctx>, compiled: FunctionValue<'ctx>) {
    let context = module.get_context();
    let name = function.get_name().to_string_lossy().into_owned();
    let thunk = module.add_function("", function.get_type(), Some(function.get_linkage()));
    thunk.as_global_value().set_visibility(function.as_global_value().get_visibility());
    thunk.set_call_conventions(function.get_call_conventions());
    copy_function_attributes(function, thunk);
    function.replace_all_uses_with(thunk);
    // SAFETY: nothing refers to the function any more, and no reference to it is kept.
    unsafe { function.delete() };
    thunk.as_global_value().set_name(&name);

    let builder = context.create_builder();
    builder.position_at_end(context.append_basic_block(thunk, "entry"));
    // Not `musttail`: a result too large for the registers goes through a pointer LLVM adds, and such a call stays one.
    // SAFETY: the call has the arguments and the attributes of the function it is in and calls one of the same type.
    unsafe {
        let thunk = thunk.as_value_ref();
        let mut args = vec![std::ptr::null_mut(); LLVMCountParams(thunk) as usize];
        LLVMGetParams(thunk, args.as_mut_ptr());
        let ty = LLVMGlobalGetValueType(thunk);
        let count = args.len() as u32;
        let target = compiled.as_value_ref();
        let call = LLVMBuildCall2(builder.as_mut_ptr(), ty, target, args.as_mut_ptr(), count, c"".as_ptr());
        debug_assert_eq!(LLVMGetInstructionOpcode(call), LLVMOpcode::LLVMCall);
        LLVMSetInstructionCallConv(call, LLVMGetFunctionCallConv(thunk));
        LLVMSetTailCallKind(call, LLVMTailCallKind::LLVMTailCallKindTail);
        // In the unit that has the compiled function, the inliner would put the copy back.
        let noinline = LLVMGetEnumAttributeKindForName("noinline".as_ptr().cast(), "noinline".len());
        let noinline = LLVMCreateEnumAttribute(LLVMGetTypeContext(ty), noinline, 0);
        LLVMAddCallSiteAttribute(call, LLVMAttributeFunctionIndex, noinline);
        for index in std::iter::once(LLVMAttributeReturnIndex).chain(1..=count) {
            let mut attributes = vec![std::ptr::null_mut(); LLVMGetAttributeCountAtIndex(thunk, index) as usize];
            LLVMGetAttributesAtIndex(thunk, index, attributes.as_mut_ptr());
            for attribute in attributes {
                LLVMAddCallSiteAttribute(call, index, attribute);
            }
        }
        if LLVMGetTypeKind(LLVMGetReturnType(ty)) == inkwell::llvm_sys::LLVMTypeKind::LLVMVoidTypeKind {
            LLVMBuildRetVoid(builder.as_mut_ptr());
        } else {
            LLVMBuildRet(builder.as_mut_ptr(), call);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;
    use inkwell::memory_buffer::MemoryBuffer;

    /// The text of a function with enough instructions to be shared, which calls `callee` first.
    fn function(linkage: &str, name: &str, callee: &str, add: u32) -> String {
        let steps: String =
            (0..MIN_INSTRUCTIONS).map(|i| format!("  %{name}.{} = add i64 %{name}.{i}, {add}\n", i + 1)).collect();
        format!(
            "define {linkage} i64 @{name}(i64 %x) {{\nentry:\n  %{name}.0 = call i64 @{callee}(i64 %x)\n{steps}  \
             ret i64 %{name}.{MIN_INSTRUCTIONS}\n}}\n"
        )
    }

    fn module<'ctx>(context: &'ctx Context, text: &str) -> Module<'ctx> {
        let buffer = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "share");
        context.create_module_from_ir(buffer).unwrap_or_else(|e| panic!("{e}\n{text}"))
    }

    /// The units after sharing, as text.
    fn share(units: &[String]) -> (Shared, Vec<String>) {
        let context = Context::create();
        let modules: Vec<Module<'_>> = units.iter().map(|text| module(&context, text)).collect();
        let found: Vec<Vec<Body>> = modules.iter().map(|m| bodies(&m.print_to_string().to_string())).collect();
        let shared = plan(&found, "carrot.lib.test");
        for (unit, module) in modules.iter().enumerate() {
            apply(module, &shared, unit);
            module.verify().unwrap_or_else(|e| panic!("{e}\n{}", module.print_to_string()));
        }
        (shared, modules.iter().map(|m| m.print_to_string().to_string()).collect())
    }

    #[test]
    fn a_named_copy_jumps_to_the_first_name_and_calls_go_straight_there() {
        let units = [
            function("", "carrot.b", "leaf", 1) + "declare i64 @leaf(i64)\n",
            function("", "carrot.a", "leaf", 1)
                + "declare i64 @leaf(i64)\ndeclare i64 @carrot.b(i64)\n\
                   define i64 @carrot.user(i64 %x) {\n  %r = call i64 @carrot.b(i64 %x)\n  ret i64 %r\n}\n\
                   @table = global ptr @carrot.b\n",
        ];
        let (shared, out) = share(&units);
        assert_eq!(shared.compiled_for("carrot.b"), Some("carrot.a"));
        assert_eq!(shared.compiled_for("carrot.a"), None);
        assert!(out[0].contains("tail call i64 @carrot.a(i64 %0)"), "{}", out[0]);
        assert!(!out[0].contains("add i64"), "{}", out[0]);
        assert!(out[1].contains("%r = call i64 @carrot.a(i64 %x)"), "{}", out[1]);
        assert!(out[1].contains("@table = global ptr @carrot.b"), "an address stays its own: {}", out[1]);
    }

    #[test]
    fn functions_whose_callees_differ_are_not_the_same() {
        let leaves = "declare i64 @one(i64)\ndeclare i64 @two(i64)\n";
        let (shared, _) = share(&[function("", "carrot.a", "one", 1) + &function("", "carrot.b", "two", 1) + leaves]);
        assert!(shared.named.is_empty());
        let (shared, _) = share(&[function("", "carrot.a", "one", 1) + &function("", "carrot.b", "one", 2) + leaves]);
        assert!(shared.named.is_empty(), "a constant differs");
    }

    #[test]
    fn functions_that_call_each_other_are_compared_as_a_whole() {
        // `a` and `b` call each other, and so do `c` and `d`: the pairs are the same.
        let units = [function("", "carrot.a", "carrot.b", 1)
            + &function("", "carrot.b", "carrot.a", 2)
            + &function("", "carrot.c", "carrot.d", 1)
            + &function("", "carrot.d", "carrot.c", 2)];
        let (shared, _) = share(&units);
        assert_eq!(shared.compiled_for("carrot.c"), Some("carrot.a"));
        assert_eq!(shared.compiled_for("carrot.d"), Some("carrot.b"));
        assert_eq!(shared.named.len(), 2);
    }

    #[test]
    fn a_local_copy_of_another_unit_goes() {
        let leaf = "declare i64 @leaf(i64)\n";
        let user = |local: &str| {
            format!("define i64 @carrot.of.{local}(i64 %x) {{\n  %r = call i64 @{local}(i64 %x)\n  ret i64 %r\n}}\n")
        };
        let units = [
            function("internal", "glue1", "leaf", 1) + leaf + &user("glue1"),
            function("internal", "glue7", "leaf", 1) + leaf + &user("glue7"),
        ];
        let (_, out) = share(&units);
        assert!(out[0].contains("define hidden i64 @carrot.lib.test.shared.1(i64 %x)"), "{}", out[0]);
        assert!(out[1].contains("%r = call i64 @carrot.lib.test.shared.1(i64 %x)"), "{}", out[1]);
        assert!(!out[1].contains("@glue7"), "{}", out[1]);
    }

    #[test]
    fn numbered_entries_are_compared_by_what_they_say() {
        // The same attribute group number and private name mean different things in the two units.
        let unit = |name: &str, text: &str, attribute: &str| {
            let steps: String = (0..MIN_INSTRUCTIONS).map(|_| "  call void @leaf(ptr @text)\n").collect();
            format!(
                "@text = private unnamed_addr constant [2 x i8] c\"{text}\"\ndeclare void @leaf(ptr)\n\
                 define void @{name}() #0 {{\n{steps}  ret void\n}}\nattributes #0 = {{ {attribute} }}\n"
            )
        };
        let (same, _) = share(&[unit("carrot.a", "%@", "nounwind"), unit("carrot.b", "%@", "nounwind")]);
        assert_eq!(same.named.len(), 1);
        let (text, _) = share(&[unit("carrot.a", "%@", "nounwind"), unit("carrot.b", "%#", "nounwind")]);
        assert!(text.named.is_empty());
        let (attribute, _) = share(&[unit("carrot.a", "%@", "nounwind"), unit("carrot.b", "%@", "cold")]);
        assert!(attribute.named.is_empty());
    }

    #[test]
    fn a_small_function_and_one_of_the_runtime_are_left_alone() {
        let small = |name: &str| format!("define i64 @{name}(i64 %x) {{\n  ret i64 %x\n}}\n");
        let leaf = "declare i64 @leaf(i64)\n";
        let runtime = function("", "carrot_rt_a", "leaf", 1) + &function("", "carrot_rt_b", "leaf", 1);
        let (shared, _) = share(&[small("carrot.a") + &small("carrot.b") + &runtime + leaf]);
        assert!(shared.named.is_empty());
    }
}
