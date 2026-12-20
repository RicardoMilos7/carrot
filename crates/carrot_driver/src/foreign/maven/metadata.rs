//! Optional, version-pinned Kotlin metadata inspection. The target JAR is never part of
//! the metadata process's classpath; only the trusted compiler installation is executable.

use super::{Tools, atomic_write, run};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const TOOL_JARS: [(&str, &str); 2] = [
    ("kotlin-metadata-jvm.jar", "e181f32a21a3cdf195f974004a42f0067c2bd9deaa2a883636748d83fdefd99d"),
    ("kotlin-stdlib.jar", "6558a3d233da56a20934b32159f9db5f86ed5816ef098f78a2c223dc6abb79dd"),
];

pub(super) type Key = (String, String, String);
pub(super) type Methods = BTreeMap<Key, Method>;

pub(super) struct Method {
    pub suspend: bool,
    pub data_constructor: bool,
    pub property: Option<String>,
    pub result: Mask,
    pub params: Vec<(String, Mask)>,
}

#[derive(Default)]
pub(super) struct Mask {
    pub nullable: Option<bool>,
    pub children: Vec<Mask>,
}

fn read_mask(input: &mut &[u8], depth: usize) -> Option<Mask> {
    if depth > 12 {
        return None;
    }
    let (kind, next) = input.split_first()?;
    *input = next;
    let nullable = match kind {
        b'Y' => Some(true),
        b'N' => Some(false),
        b'?' => None,
        _ => return None,
    };
    let mut children = Vec::new();
    if let Some(tail) = input.strip_prefix(b"(") {
        *input = tail;
        loop {
            if let Some(tail) = input.strip_prefix(b")") {
                if children.is_empty() {
                    return None;
                }
                *input = tail;
                break;
            }
            if children.len() >= 24 {
                return None;
            }
            children.push(read_mask(input, depth + 1)?);
        }
    }
    Some(Mask { nullable, children })
}

fn mask(text: &str) -> Option<Mask> {
    let mut input = text.as_bytes();
    let result = read_mask(&mut input, 0)?;
    input.is_empty().then_some(result)
}

fn parse(output: &str) -> Result<Methods, String> {
    let mut rows = Methods::new();
    for row in output.lines() {
        let read = || -> Option<(Key, Method)> {
            let mut columns = row.split('\t');
            let class = columns.next()?;
            let method = columns.next()?;
            let descriptor = columns.next()?;
            let kind = columns.next()?;
            if !matches!(kind, "S" | "F" | "D" | "G") {
                return None;
            }
            let suspend = kind == "S";
            let data_constructor = kind == "D";
            let result = mask(columns.next()?)?;
            let property = if kind == "G" { Some(columns.next()?.to_string()) } else { None };
            let params: Vec<_> = columns
                .map(|column| {
                    let (name, value) = column.split_once('=')?;
                    Some((name.to_string(), mask(value)?))
                })
                .collect::<Option<_>>()?;
            if !super::safe_class(class) || method.len() > 256 || descriptor.len() > 4096 || params.len() > 24 {
                return None;
            }
            Some((
                (class.into(), method.into(), descriptor.into()),
                Method { suspend, data_constructor, property, result, params },
            ))
        };
        let (key, method) = read().ok_or("invalid output from the pinned Kotlin metadata scanner")?;
        if rows.len() >= super::MAX_MEMBERS || rows.insert(key, method).is_some() {
            return Err("duplicate or oversized Kotlin method metadata table".into());
        }
    }
    Ok(rows)
}

pub(super) fn inspect(
    tools: &Tools,
    cache: &Path,
    first: &Path,
    classes: &BTreeSet<String>,
) -> Result<Option<Methods>, String> {
    let Some(home) = std::env::var_os("CARROT_KOTLIN_HOME").or_else(|| std::env::var_os("KOTLIN_HOME")) else {
        return Ok(None);
    };
    let home = PathBuf::from(home);
    if !home.is_absolute() {
        return Err("CARROT_KOTLIN_HOME must be an absolute path to the official Kotlin 2.2.21 distribution".into());
    }
    if classes.is_empty() {
        return Ok(Some(Methods::new()));
    }
    let mut jars = Vec::new();
    for (name, digest) in TOOL_JARS {
        let path = home.join("lib").join(name);
        let data = crate::foreign::read_bounded(&path, 8 * 1024 * 1024)
            .map_err(|why| format!("Kotlin metadata requires the official Kotlin 2.2.21 distribution: {why}"))?;
        if carrot_sha256::hex(&data) != digest {
            return Err(format!(
                "Kotlin metadata tool {} differs from pinned Kotlin 2.2.21 release bytes",
                path.display()
            ));
        }
        jars.push(path);
    }
    let source = cache.join("CarrotKotlinMetadata.java");
    let input = cache.join("maven-kotlin-classes.txt");
    let scanner = include_str!("metadata.java");
    let names = classes.iter().map(String::as_str).collect::<Vec<_>>().join("\n");
    let scan_key = carrot_sha256::hex(
        format!("{}\n{}\n{scanner}\n{names}\n{:?}", tools.version, first.display(), TOOL_JARS).as_bytes(),
    );
    let cache_output = cache.join(format!("kotlin-metadata-{scan_key}.txt"));
    if let Ok(bytes) = crate::foreign::read_bounded(&cache_output, super::TOOL_OUTPUT as usize)
        && let Ok(text) = std::str::from_utf8(&bytes)
        && let Some((digest, payload)) = text.split_once('\n')
        && carrot_sha256::hex(payload.as_bytes()) == digest
        && let Ok(table) = parse(payload)
    {
        return Ok(Some(table));
    }
    atomic_write(&source, scanner.as_bytes())?;
    atomic_write(&input, names.as_bytes())?;
    let class_path = super::class_path(&jars)?;
    let stdout = run(
        &tools.java,
        [
            OsStr::new("--class-path"),
            class_path.as_os_str(),
            source.as_os_str(),
            jars[0].as_os_str(),
            jars[1].as_os_str(),
            first.as_os_str(),
            input.as_os_str(),
        ],
    )?;
    let table = parse(&stdout)?;
    let digest = carrot_sha256::hex(stdout.as_bytes());
    atomic_write(&cache_output, format!("{digest}\n{stdout}").as_bytes())?;
    Ok(Some(table))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kotlin_method_masks_keep_nesting_and_reject_bad_output() {
        let sample = "demo.PublicKt\tlookup\t(Ljava/util/Map;)Ljava/util/List;\tF\tN(Y)\tentries=N(NN(Y))";
        let table = parse(sample).unwrap();
        let method = table.values().next().unwrap();
        assert!(!method.suspend);
        assert_eq!(method.result.children[0].nullable, Some(true));
        assert_eq!(method.params[0].0, "entries");
        assert_eq!(method.params[0].1.children[1].children[0].nullable, Some(true));
        assert!(mask("Y()").is_none());
        assert!(mask("Y(N").is_none());
        assert!(mask("Y(N))").is_none());
        assert!(parse(&format!("{sample}\n{sample}")).is_err());
    }
}
