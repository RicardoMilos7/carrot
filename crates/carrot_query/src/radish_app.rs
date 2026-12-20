//! Lower the opt-in Radish entry point without rewriting user files or changing source offsets.

use carrot_diag::{Code, Diagnostics};
use carrot_syntax::ast::{self, ExprKind, Item};
use carrot_tir::target::Target;

const NAME: &str = "radish_app";
const EXPORTS: &[&str] = &[
    "radish_web_start",
    "radish_web_resize",
    "radish_web_frame",
    "radish_web_event",
    "radish_web_stop",
    "radish_web_config",
];

pub(crate) fn expand(source: &ast::File, target: Target, diags: &mut Diagnostics) -> Option<ast::File> {
    let mut applications = source
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(f) => Some(f),
            _ => None,
        })
        .flat_map(|f| f.annotations.iter().filter(|a| a.name.name == NAME).map(move |a| (f, a)));
    let (factory, annotation) = applications.next()?;
    let span = annotation.span;
    let fail = |diags: &mut Diagnostics, message: &str| {
        diags.error(Code::INVALID_ANNOTATION, span, message);
    };
    let mut result = source.clone();
    for item in &mut result.items {
        if let Item::Fn(f) = item {
            f.annotations.retain(|a| a.name.name != NAME);
        }
    }
    if applications.next().is_some() {
        fail(diags, "the entry module must have exactly one #[radish_app]");
        return Some(result);
    }
    if factory.name.name == "main"
        || !factory.params.is_empty()
        || !factory.generics.is_empty()
        || !factory.has_body
        || factory.is_unsafe
        || factory.ret.is_none()
    {
        fail(
            diags,
            "#[radish_app] needs a safe, non-generic, zero-argument model factory with an explicit return type, not main",
        );
        return Some(result);
    }
    if source.items.iter().any(|item| match item {
        Item::Fn(f) => f.name.name == "main" || EXPORTS.contains(&f.name.name.as_str()),
        Item::ExternFn(f) => f.decl.name.name == "main" || EXPORTS.contains(&f.decl.name.name.as_str()),
        _ => false,
    }) {
        fail(
            diags,
            "#[radish_app] generates the entry point; remove explicit main and radish_web_* exports or remove the annotation",
        );
        return Some(result);
    }
    let type_name = |arg: &ast::Arg| match &arg.expr.kind {
        ExprKind::Name { name, args } if args.is_empty() && !arg.mut_marker => Some(name.name.clone()),
        _ => None,
    };
    let [model, message, config @ ..] = annotation.args.as_slice() else {
        fail(diags, "write #[radish_app(Model, Msg)] with two type names");
        return Some(result);
    };
    let (Some(model), Some(message)) =
        (type_name(model).filter(|_| model.name.is_none()), type_name(message).filter(|_| message.name.is_none()))
    else {
        fail(diags, "write #[radish_app(Model, Msg)] with two type names; use local type aliases for compound types");
        return Some(result);
    };
    let mut desktop = None;
    let mut browser = None;
    for arg in config {
        let slot = match arg.name.as_ref().map(|name| name.name.as_str()) {
            Some("desktop") => &mut desktop,
            Some("browser") => &mut browser,
            _ => {
                fail(diags, "Radish config must be named desktop or browser");
                return Some(result);
            }
        };
        let Some(config) = type_name(arg).filter(|_| slot.is_none()) else {
            fail(diags, "each Radish config must name one zero-argument factory, without duplicates");
            return Some(result);
        };
        *slot = Some(config);
    }
    let name = &factory.name.name;
    let alias = "__carrot_radish_entry";
    let import = format!("priv use radish as {alias}\n");
    // Generated spans select legacy parameter syntax. Explicit ownership keeps JS scalar exports by value.
    let mut body = if target.is_browser() {
        format!(
            r#"
fn main() {{}}
js fn radish_web_start(own width: f64, own height: f64, own scale: f64, own flags: i32): i32 {{
    {alias}.mount_browser<{model}, {message}>({name}(), width, height, scale, flags)
}}
js fn radish_web_resize(own width: f64, own height: f64, own scale: f64): i32 {{
    {alias}.browser_resize(width, height, scale)
}}
js fn radish_web_frame(own delta_ms: f64): i32 {{
    {alias}.browser_frame(delta_ms)
}}
js fn radish_web_event(own kind: i32, own x: f64, own y: f64, own a: i32, own b: i32): i32 {{
    {alias}.browser_event(kind, x, y, a, b)
}}
js fn radish_web_stop(): i32 {{
    {alias}.browser_stop()
}}
"#
        )
    } else if target.is_wasm() {
        fail(diags, "#[radish_app] supports native desktop and wasm32-browser, not wasm32-wasi");
        return Some(result);
    } else {
        // Type names are lexer-validated identifiers, so they cannot escape the title string.
        if let Some(config) = desktop {
            format!("fn main(): Result<()> {{\n    {alias}.run_with<{model}, {message}>({name}(), {config}())\n}}\n")
        } else {
            format!("fn main(): Result<()> {{\n    {alias}.run<{model}, {message}>({name}(), \"{model}\")\n}}\n")
        }
    };
    if target.is_browser()
        && let Some(config) = browser
    {
        body.push_str(&format!(
            "js fn radish_web_config(): i32 {{\n    let options: {alias}.BrowserOptions = {config}()\n    options.host_config()\n}}\n"
        ));
    }
    let mut scratch = Diagnostics::default();
    let mut generated = carrot_syntax::parse(span.file, &(import + &body), &mut scratch);
    if scratch.has_errors() {
        fail(diags, "could not generate #[radish_app] with these type names");
        return Some(result);
    }
    carrot_syntax::spans::map_spans(&mut generated, &mut |at| *at = span);
    result.uses.append(&mut generated.uses);
    result.items.append(&mut generated.items);
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use carrot_diag::FileId;

    #[test]
    fn generates_target_specific_exports_and_keeps_source_unmodified() {
        let mut diags = Diagnostics::default();
        let file =
            carrot_syntax::parse(FileId(0), "#[radish_app(Model, Msg)]\nfn init(): Model { Model.new() }", &mut diags);
        assert!(!diags.has_errors());
        let browser = expand(&file, Target::parse("wasm32-browser").unwrap(), &mut diags).unwrap();
        let desktop = expand(&file, Target::host(), &mut diags).unwrap();
        assert!(!diags.has_errors());
        let exports = browser
            .items
            .iter()
            .filter_map(|item| match item {
                Item::ExternFn(f) if f.abi == "js" => Some(f.decl.name.name.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(exports, &EXPORTS[..5]);
        assert!(!desktop.items.iter().any(|item| matches!(item, Item::ExternFn(_))));
        assert!(desktop.items.iter().any(|item| matches!(item, Item::Fn(f) if f.name.name == "main")));
        assert!(matches!(&file.items[0], Item::Fn(f) if f.annotations.len() == 1));
    }

    #[test]
    fn rejects_invalid_factories_conflicts_and_wasi() {
        for (text, target) in [
            ("#[radish_app(Model)]\nfn init(): Model { Model.new() }", "wasm32-browser"),
            ("#[radish_app(Model, Msg)]\nfn init(value: i32): Model { Model.new() }", "wasm32-browser"),
            ("#[radish_app(Model, Msg)]\nfn init(): Model { Model.new() }\nfn main() {}", "wasm32-browser"),
            (
                "#[radish_app(Model, Msg)]\n#[radish_app(Model, Msg)]\nfn init(): Model { Model.new() }",
                "wasm32-browser",
            ),
            ("#[radish_app(Model, Msg)]\nfn init(): Model { Model.new() }", "wasm32-wasi"),
        ] {
            let mut diags = Diagnostics::default();
            let file = carrot_syntax::parse(FileId(0), text, &mut diags);
            assert!(!diags.has_errors(), "{text}");
            expand(&file, Target::parse(target).unwrap(), &mut diags).unwrap();
            assert_eq!(diags.error_count(), 1, "{text}");
        }
    }
}
