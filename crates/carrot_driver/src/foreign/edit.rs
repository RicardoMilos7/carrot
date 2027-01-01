//! Comment-preserving package-manager edits. Resolution always sees the proposed manifest in memory first.

use std::{path::PathBuf, process::ExitCode};

use carrot_query::package::{
    foreign::{section_name, source_range},
    parse_manifest_text, strip_comment,
};
use carrot_query::platform::Platform;
use carrot_tir::target::Target;

use super::*;

pub(crate) fn handles(argv: &[String]) -> bool {
    argv.iter().any(|arg| arg == "--foreign" || arg.starts_with("--foreign="))
}

#[derive(Default)]
struct Args {
    kind: Option<Kind>,
    alias: Option<String>,
    package: Option<String>,
    version: Option<String>,
    manifest: Option<PathBuf>,
    platform: Option<Platform>,
    target: Option<Target>,
    options: Vec<(String, String)>,
    features: Vec<String>,
    default_features: Option<bool>,
    offline: bool,
}

fn parse(argv: &[String], add: bool) -> Result<Option<Args>, String> {
    let mut args = Args::default();
    let mut iter = argv.iter();
    while let Some(arg) = iter.next() {
        let (opt, inline) = arg
            .split_once('=')
            .filter(|(opt, _)| opt.starts_with("--"))
            .map_or((arg.as_str(), None), |(key, value)| (key, Some(value)));
        let mut value =
            || inline.or_else(|| iter.next().map(String::as_str)).ok_or_else(|| format!("`{opt}` requires a value"));
        match opt {
            "-h" | "--help" if inline.is_none() => return Ok(None),
            "--foreign" if args.kind.is_none() => {
                args.kind =
                    Some(Kind::from_name(value()?).ok_or("expected npm, pypi, crates, maven, swiftpm, or nuget")?);
            }
            "--package" if add && args.package.is_none() => args.package = Some(value()?.into()),
            "--version" if add && args.version.is_none() => args.version = Some(value()?.into()),
            "--manifest-path" if args.manifest.is_none() => args.manifest = Some(PathBuf::from(value()?)),
            "--target" => {
                let raw = value()?;
                if let Ok(platform) = Platform::parse(raw) {
                    if args.platform.is_some() {
                        return Err("give at most one platform `--target`".into());
                    }
                    args.platform = Some(platform);
                } else if let Ok(target) = Target::parse(raw) {
                    if args.target.is_some() {
                        return Err("give at most one target triple `--target`".into());
                    }
                    args.target = Some(target);
                } else {
                    return Err(format!(
                        "unknown target `{raw}`: use a platform key (`windows`, `linux`, `macos`, `wasi`, `browser`, `android`, `ios`, or `unix`) \
                         to select a `[target.<platform>.foreign.<registry>]` table, or a supported target triple to \
                         prepare bindings for that target"
                    ));
                }
            }
            "--offline" if inline.is_none() => args.offline = true,
            "--features" if add => args.features.extend(carrot_query::features::split_request(value()?)),
            "--no-default-features" if add && inline.is_none() => args.default_features = Some(false),
            "--foreign-option" if add => {
                let (key, value) = value()?.split_once('=').ok_or("expected --foreign-option key=TOML-value")?;
                if !key.bytes().all(|c| c.is_ascii_lowercase() || c == b'-' || c == b'_')
                    || key.is_empty()
                    || matches!(key, "package" | "version")
                    || value.is_empty()
                    || value.chars().any(char::is_control)
                    || strip_comment(value) != value
                {
                    return Err("invalid --foreign-option: expected a key and one uncommented TOML value".into());
                }
                args.options.push((key.into(), value.into()));
            }
            _ if opt.starts_with('-') => return Err(format!("unknown, repeated, or inapplicable option `{arg}`")),
            _ if args.alias.is_none() => args.alias = Some(arg.clone()),
            _ => return Err(format!("unexpected argument `{arg}`")),
        }
    }
    let alias = args.alias.as_deref().ok_or("give the Carrot import alias")?;
    if !carrot_query::package::is_ident(alias) {
        return Err(format!("`{alias}` is not a Carrot module identifier"));
    }
    if args.kind.is_none() {
        return Err("select a registry with --foreign npm|pypi|crates|maven|swiftpm|nuget".into());
    }
    if add && args.version.is_none() {
        return Err("give a version requirement with --version".into());
    }
    Ok(Some(args))
}

fn entry(args: &Args) -> String {
    use carrot_query::lockfile::quote;
    let version = quote(args.version.as_deref().expect("checked add arguments"));
    if args.package.is_none() && args.options.is_empty() && args.features.is_empty() && args.default_features.is_none()
    {
        return version;
    }
    let mut fields = Vec::new();
    if let Some(package) = &args.package {
        fields.push(format!("package = {}", quote(package)));
    }
    fields.push(format!("version = {version}"));
    for (key, value) in &args.options {
        fields.push(format!("{key} = {value}"));
    }
    if !args.features.is_empty() {
        let items: Vec<_> = args.features.iter().map(|name| quote(name)).collect();
        fields.push(format!("features = [{}]", items.join(", ")));
    }
    if args.default_features.is_some() {
        fields.push("default-features = false".into());
    }
    format!("{{ {} }}", fields.join(", "))
}

fn edited_text(before: &str, path: &Path, args: &Args, add: bool) -> Result<(String, bool), String> {
    let manifest = parse_manifest_text(before, path)?;
    let kind = args.kind.expect("checked registry");
    let alias = args.alias.as_deref().expect("checked alias");
    let section = section_name(args.platform, kind);
    if let Some(previous) = manifest.foreign.iter().find(|d| d.alias == alias) {
        if previous.kind != kind
            || (add && previous.target != args.platform)
            || (!add && args.platform.is_some() && previous.target != args.platform)
        {
            let previous_section = section_name(previous.target, previous.kind);
            return Err(format!("`{alias}` is declared in [{previous_section}], not [{section}]"));
        }
        let span = source_range(before, previous.line).ok_or("cannot locate the declaration to edit")?;
        let original = &before[span.clone()];
        let indentation = &original[..original.len() - original.trim_start().len()];
        let value = original.trim_end_matches(['\r', '\n']);
        let without_comment = strip_comment(value);
        let suffix = &value[without_comment.trim_end().len()..];
        let line_end = &original[value.len()..];
        let mut proposed = before[..span.start].to_owned();
        if add {
            proposed.push_str(indentation);
            proposed.push_str(&format!("{alias} = {}", entry(args)));
            proposed.push_str(suffix);
            proposed.push_str(line_end);
        } else if let Some(at) = suffix.find('#') {
            proposed.push_str(indentation);
            proposed.push_str(&suffix[at..]);
            proposed.push_str(line_end);
        }
        proposed.push_str(&before[span.end..]);
        return Ok((proposed, true));
    }
    if !add {
        return Err(format!("[{section}] has no dependency called `{alias}`"));
    }
    if manifest.deps.iter().chain(&manifest.dev_deps).any(|dep| dep.name == alias)
        || manifest.rust.crates.iter().any(|(name, _)| name == alias)
    {
        return Err(format!("`{alias}` already names another dependency"));
    }
    Ok(carrot_pkg::add::set_dependency_in(before, alias, &entry(args), &section))
}

pub(crate) fn run(argv: &[String], add: bool) -> ExitCode {
    let command = if add { "add" } else { "remove" };
    let args = match parse(argv, add) {
        Ok(Some(args)) => args,
        Ok(None) => {
            crate::cli::print_help(command);
            return ExitCode::SUCCESS;
        }
        Err(why) => return crate::cli::usage_error(command, &why),
    };
    let alias = args.alias.as_deref().expect("checked alias");
    let result = (|| {
        let project = crate::add::manifest_dir(args.manifest.as_deref())?;
        let path = project.join("carrot.toml");
        let before = read_bounded(&path, MANIFEST_LIMIT)?;
        let text = std::str::from_utf8(&before).map_err(|_| "invalid manifest UTF-8")?;
        let (proposed, replaced) = edited_text(text, &path, &args, add)?;
        let manifest = parse_manifest_text(&proposed, &path)?;
        let target = args.target.unwrap_or_else(Target::host);
        let mode = Mode {
            offline: crate::effective_offline(args.offline, &project),
            locked: false,
            build: false,
            release: false,
            sync_native: true,
            immutable: false,
        };
        let explicit_native_rust = add
            && args.kind == Some(Kind::Crates)
            && target == Target::host()
            && manifest.foreign.iter().any(|d| d.alias == alias && d.active_on(target.triple()));
        let explicit_native_swift = add
            && args.kind == Some(Kind::SwiftPm)
            && target == Target::host()
            && manifest.foreign.iter().any(|d| d.alias == alias && d.active_on(target.triple()));
        let edit = Edit {
            before: &before,
            after: proposed.as_bytes(),
            trusted_rust_alias: explicit_native_rust.then_some(alias),
            trusted_swift_alias: explicit_native_swift.then_some(alias),
        };
        let outcome = prepare_or_edit(&project, &manifest, target.triple(), mode, Some(edit), resolve_provider)?;
        if add && args.kind == Some(Kind::Crates) {
            if explicit_native_rust {
                println!("Prepared native Rust bindings for `{alias}`");
            } else {
                eprintln!("note: Rust bindings for `{alias}` will be generated on an applicable native host");
            }
        }
        // Editing unrelated declarations must not execute a different crate's build scripts.
        // Its note stays actionable until the user explicitly adds or builds it.
        for (_, _, note) in outcome.notes.iter().take(1) {
            eprintln!("note: {note}");
        }
        Ok::<bool, String>(replaced)
    })();
    match result {
        Ok(replaced) => {
            let action = if !add {
                "Removed"
            } else if replaced {
                "Replaced"
            } else {
                "Added"
            };
            println!("{action} foreign dependency `{alias}`");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("error[{}]: {why}", carrot_diag::Code::FOREIGN_DEPENDENCY.0);
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_replaces_only_the_foreign_declaration_and_preserves_comments() {
        let manifest = "[package]\r\nname = \"app\"\r\n\r\n[foreign.npm]\r\n# its own line\r\n  kit = {\r\n    package=\"@org/old\",\r\n    version=\"1\"\r\n  } # same line\r\n\r\n[lint]\r\n";
        let args =
            Args { kind: Some(Kind::Npm), alias: Some("kit".into()), version: Some("2".into()), ..Args::default() };
        let (changed, already) = edited_text(manifest, Path::new("carrot.toml"), &args, true).unwrap();
        assert!(already);
        assert!(changed.contains("# its own line\r\n  kit = \"2\" # same line\r\n"));
        assert!(changed.ends_with("\r\n[lint]\r\n"));
        let (removed, _) = edited_text(&changed, Path::new("carrot.toml"), &args, false).unwrap();
        assert!(removed.contains("# its own line\r\n  # same line\r\n"));
    }

    #[test]
    fn option_parsing_does_not_permit_new_statements_or_override_the_package_selector() {
        let cmd = |option: &str| {
            ["kit", "--foreign=pypi", "--version=1", "--foreign-option", option]
                .iter()
                .map(|arg| (*arg).into())
                .collect::<Vec<String>>()
        };
        for value in ["python=\"3.12.16\"\n[build]", "package=\"other\"", "python=\"version\" # comment"] {
            assert!(parse(&cmd(value), true).is_err());
        }
        let args = parse(&cmd("python=\"3.12.16\""), true).unwrap().unwrap();
        assert_eq!(entry(&args), "{ version = \"1\", python = \"3.12.16\" }");
    }

    #[test]
    fn target_platform_and_triple_parse_and_edit_foreign_tables() {
        let to_args = |items: &[&str]| items.iter().map(|s| (*s).into()).collect::<Vec<String>>();
        let both = parse(
            &to_args(&[
                "escape",
                "--foreign",
                "npm",
                "--version",
                "5.0.0",
                "--target",
                "browser",
                "--target",
                "wasm32-browser",
            ]),
            true,
        )
        .unwrap()
        .unwrap();
        assert_eq!(both.platform, Some(Platform::Browser));
        assert_eq!(both.target, Some(Target::parse("wasm32-browser").unwrap()));

        let bad = parse(&to_args(&["kit", "--foreign", "npm", "--version", "1", "--target", "bogus"]), true);
        assert!(bad.err().unwrap().contains("unknown target `bogus`"));
        let dup_platform = parse(
            &to_args(&["kit", "--foreign", "npm", "--version", "1", "--target", "linux", "--target", "macos"]),
            true,
        );
        assert!(dup_platform.err().unwrap().contains("at most one platform `--target`"));
        let dup_triple = parse(
            &to_args(&[
                "kit",
                "--foreign",
                "npm",
                "--version",
                "1",
                "--target",
                "x86_64-unknown-linux-gnu",
                "--target",
                "wasm32-browser",
            ]),
            true,
        );
        assert!(dup_triple.err().unwrap().contains("at most one target triple `--target`"));

        let before = "[package]\nname = \"app\"\n\n# keep comment\n[dependencies]\nlib = \"../lib\"\n";
        let add_unix = Args {
            kind: Some(Kind::Npm),
            alias: Some("express".into()),
            version: Some("5.0.0".into()),
            platform: Some(Platform::Unix),
            ..Args::default()
        };
        let (added, replaced) = edited_text(before, Path::new("carrot.toml"), &add_unix, true).unwrap();
        assert!(!replaced);
        assert!(added.contains("# keep comment\n[dependencies]\nlib = \"../lib\"\n"), "{added}");
        assert!(added.contains("[target.unix.foreign.npm]\nexpress = \"5.0.0\"\n"), "{added}");

        // Cross-table collision is rejected.
        let wrong_target = Args { platform: Some(Platform::Windows), ..add_unix.clone_for_test() };
        let err = edited_text(&added, Path::new("carrot.toml"), &wrong_target, true).unwrap_err();
        assert!(err.contains("[target.unix.foreign.npm]") && err.contains("[target.windows.foreign.npm]"), "{err}");

        // Same-table update replaces in place.
        let updated_args = Args { version: Some("5.1.0".into()), ..add_unix.clone_for_test() };
        let (updated, replaced) = edited_text(&added, Path::new("carrot.toml"), &updated_args, true).unwrap();
        assert!(replaced);
        assert!(updated.contains("[target.unix.foreign.npm]\nexpress = \"5.1.0\"\n"), "{updated}");

        // Removing without specifying `--target` finds the target table entry; wrong `--target` refuses.
        let wrong_remove = Args { platform: Some(Platform::Windows), ..add_unix.clone_for_test() };
        assert!(edited_text(&updated, Path::new("carrot.toml"), &wrong_remove, false).is_err());
        let plain_remove = Args { platform: None, ..add_unix };
        let (removed, _) = edited_text(&updated, Path::new("carrot.toml"), &plain_remove, false).unwrap();
        assert!(!removed.contains("express ="), "{removed}");
        assert!(removed.contains("# keep comment\n[dependencies]\nlib = \"../lib\"\n"), "{removed}");
    }

    impl Args {
        fn clone_for_test(&self) -> Self {
            Self {
                kind: self.kind,
                alias: self.alias.clone(),
                package: self.package.clone(),
                version: self.version.clone(),
                manifest: self.manifest.clone(),
                platform: self.platform,
                target: self.target,
                options: self.options.clone(),
                features: self.features.clone(),
                default_features: self.default_features,
                offline: self.offline,
            }
        }
    }
}
