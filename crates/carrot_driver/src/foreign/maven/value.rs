//! By-value Kotlin data classes and explicitly selected Java beans. No runtime
//! reflection is used to infer property shape, constructor or accessor matches.

use super::{JvmEnum, JvmRecord, Ty, class_name, declaration_types, metadata, safe_class, signature_descriptor};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

const MAX_FIELDS: usize = 24;
const MAX_SHAPE_ROUNDS: usize = 8;

struct Declaration<'a> {
    name: &'a str,
    signature: &'a str,
    jvm: &'a str,
}

#[derive(Default)]
struct Class<'a> {
    declared: Vec<Declaration<'a>>,
    concrete: bool,
    inherits: bool,
}

fn public_declarations(dump: &str) -> BTreeMap<&str, Class<'_>> {
    let mut result = BTreeMap::<&str, Class<'_>>::new();
    let mut owner = "";
    let mut pending = "";
    for line in dump.lines().map(str::trim) {
        if line.starts_with("public ") && line.ends_with('{') {
            owner = class_name(line).unwrap_or("");
            if owner.is_empty() {
                continue;
            }
            let class = result.entry(owner).or_default();
            class.concrete = line.split_ascii_whitespace().any(|token| token == "class")
                && !line.split_ascii_whitespace().any(|token| token == "abstract")
                && !line.contains(&format!("class {owner}<"));
            class.inherits = line.contains(" extends ") && !line.contains(" extends java.lang.Object ");
            pending = "";
        } else if let Some(descriptor) = line.strip_prefix("descriptor: ")
            && !pending.is_empty()
        {
            if let Some((head, _)) = pending.split_once('(')
                && let Some(name) = head.split_ascii_whitespace().last()
                && !pending.split_ascii_whitespace().any(|part| part == "static")
                && let Some(class) = result.get_mut(owner)
            {
                class.declared.push(Declaration { name, signature: pending, jvm: descriptor });
            }
            pending = "";
        } else if line.starts_with("public ") && line.ends_with(';') {
            pending = line;
        }
    }
    result
}

fn valid_name(name: &str) -> bool {
    name != "_" && !name.contains('.') && safe_class(name) && carrot_syntax::token::TokenKind::keyword(name).is_none()
}

fn method_types(
    owner: &str,
    method: &Declaration<'_>,
    methods: Option<&metadata::Methods>,
    enums: &BTreeMap<String, JvmEnum>,
    records: &BTreeMap<String, JvmRecord>,
) -> Option<(Vec<Ty>, Ty)> {
    if method.signature.contains("...") {
        return None;
    }
    let constructor = method.name == owner;
    let (args, ret) = declaration_types(method.signature, method.name, constructor)?;
    let mut descriptor = method.jvm.strip_prefix('(')?;
    let mut argument_types = Vec::new();
    let name = if constructor { "<init>" } else { method.name };
    let metadata = methods.and_then(|table| table.get(&(owner.into(), name.into(), method.jvm.into())));
    let metadata = metadata.filter(|entry| !entry.suspend && entry.params.len() == args.len());
    for (i, argument) in args.into_iter().enumerate() {
        let kind = signature_descriptor(&mut descriptor, argument, false, enums, records)?;
        argument_types.push(if let Some(entry) = metadata { kind.refine(&entry.params[i].1)? } else { kind });
    }
    descriptor = descriptor.strip_prefix(')')?;
    let result = signature_descriptor(&mut descriptor, ret, true, enums, records)?;
    if !descriptor.is_empty() {
        return None;
    }
    let result = if let Some(entry) = metadata { result.refine(&entry.result)? } else { result };
    Some((argument_types, result))
}

fn same_wire(left: &Ty, right: &Ty) -> bool {
    left.carrot() == right.carrot() && left.java() == right.java()
}

fn kotlin_value(
    owner: &str,
    class: &Class<'_>,
    methods: &metadata::Methods,
    enums: &BTreeMap<String, JvmEnum>,
    records: &BTreeMap<String, JvmRecord>,
) -> Result<JvmRecord, String> {
    let [((_, _, descriptor), primary)] = methods
        .iter()
        .filter(|((class, _, _), entry)| class == owner && entry.data_constructor)
        .collect::<Vec<_>>()[..]
    else {
        return Err("expected exactly one public Kotlin data-class primary constructor".into());
    };
    let method = class
        .declared
        .iter()
        .find(|method| method.name == owner && method.jvm == descriptor)
        .ok_or("Kotlin metadata primary constructor is not a public JVM constructor")?;
    let (types, result) = method_types(owner, method, Some(methods), enums, records)
        .ok_or("unsupported Kotlin data-class constructor property type")?;
    if !matches!(result, Ty::Unit)
        || types.is_empty()
        || types.len() > MAX_FIELDS
        || types.len() != primary.params.len()
    {
        return Err("Kotlin data class must have 1–24 supported primary constructor properties".into());
    }
    let mut fields = Vec::new();
    let mut getters = Vec::new();
    for ((field, _), kind) in primary.params.iter().zip(types) {
        if !valid_name(field) {
            return Err(format!("invalid Kotlin wire property name {field:?}"));
        }
        let [(getter, descriptor)] = methods
            .iter()
            .filter_map(|((class, method, desc), entry)| {
                (class == owner && entry.property.as_ref() == Some(field)).then_some((method, desc))
            })
            .collect::<Vec<_>>()[..]
        else {
            return Err(format!("Kotlin data-class property {field:?} does not have one public JVM getter"));
        };
        let getter = class
            .declared
            .iter()
            .find(|method| method.name == getter && method.jvm == descriptor)
            .ok_or_else(|| format!("Kotlin property getter for {field:?} is not public"))?;
        let (args, result) = method_types(owner, getter, Some(methods), enums, records)
            .ok_or_else(|| format!("unsupported getter type for Kotlin data-class property {field:?}"))?;
        if !args.is_empty() || !same_wire(&kind, &result) || !valid_name(getter.name) {
            return Err(format!("Kotlin getter for {field:?} differs from its constructor parameter"));
        }
        fields.push((field.clone(), kind));
        getters.push(getter.name.to_string());
    }
    Ok(JvmRecord { name: String::new(), fields, getters, setters: Vec::new() })
}

fn java_property(name: &str, prefix: &str) -> Option<String> {
    let suffix = name.strip_prefix(prefix)?;
    let mut letters = suffix.chars();
    let first = letters.next()?.is_ascii_uppercase().then(|| suffix.as_bytes()[0] as char)?;
    let property = if letters.clone().next().is_some_and(|next| next.is_ascii_uppercase()) {
        suffix.to_string()
    } else {
        format!("{}{}", first.to_ascii_lowercase(), letters.as_str())
    };
    valid_name(&property).then_some(property)
}

fn java_bean(
    owner: &str,
    class: &Class<'_>,
    enums: &BTreeMap<String, JvmEnum>,
    records: &BTreeMap<String, JvmRecord>,
) -> Result<JvmRecord, String> {
    if class.inherits {
        return Err("inherited Java bean state is not a supported value shape".into());
    }
    if !class.declared.iter().any(|method| method.name == owner && method.jvm == "()V") {
        return Err("Java bean requires a public zero-argument constructor".into());
    }
    let mut readers = BTreeMap::new();
    let mut writers = BTreeMap::new();
    for method in &class.declared {
        let getter = method
            .jvm
            .starts_with("()")
            .then(|| {
                java_property(method.name, "get")
                    .or_else(|| (method.jvm == "()Z").then(|| java_property(method.name, "is")).flatten())
            })
            .flatten();
        if let Some(property) = getter {
            if readers.insert(property.clone(), method).is_some() {
                return Err(format!("ambiguous getter for Java bean property {property:?}"));
            }
        } else if method.jvm.ends_with(")V")
            && let Some(property) = java_property(method.name, "set")
            && writers.insert(property.clone(), method).is_some()
        {
            return Err(format!("ambiguous setter for Java bean property {property:?}"));
        }
    }
    if readers.is_empty() || readers.len() > MAX_FIELDS || readers.keys().ne(writers.keys()) {
        return Err("Java bean requires 1–24 paired public property getters and setters".into());
    }
    let mut fields = Vec::new();
    let mut getters = Vec::new();
    let mut setters = Vec::new();
    for (property, getter) in readers {
        let setter = writers[&property];
        let (getter_args, kind) = method_types(owner, getter, None, enums, records)
            .ok_or_else(|| format!("unsupported Java bean getter type for {property:?}"))?;
        let (arguments, result) = method_types(owner, setter, None, enums, records)
            .ok_or_else(|| format!("unsupported Java bean setter type for {property:?}"))?;
        let [input] = arguments.as_slice() else {
            return Err(format!("Java bean property setter {property:?} must take exactly one parameter"));
        };
        if !getter_args.is_empty() || !matches!(result, Ty::Unit) || !same_wire(&kind, input) {
            return Err(format!("Java bean getter/setter types differ for {property:?}"));
        }
        fields.push((property, kind));
        getters.push(getter.name.into());
        setters.push(setter.name.into());
    }
    Ok(JvmRecord { name: String::new(), fields, getters, setters })
}

pub(super) fn append_values(
    dump: &str,
    enums: &BTreeMap<String, JvmEnum>,
    records: &mut BTreeMap<String, JvmRecord>,
    metadata: Option<&metadata::Methods>,
    beans: &[String],
) -> Result<Vec<String>, String> {
    let classes = public_declarations(dump);
    let explicit: BTreeSet<_> = beans.iter().map(String::as_str).collect();
    if explicit.len() != beans.len() {
        return Err("duplicate Maven Java bean declaration".into());
    }
    let mut names: BTreeSet<_> = records
        .values()
        .map(|shape| shape.name.clone())
        .chain(enums.values().map(|shape| shape.name.clone()))
        .collect();
    let mut pending = explicit.clone();
    if let Some(methods) = metadata {
        pending.extend(methods.iter().filter_map(|((owner, _, _), meta)| {
            (meta.data_constructor && !records.contains_key(owner)).then_some(owner.as_str())
        }));
    }
    let mut failed = BTreeMap::new();
    for _ in 0..MAX_SHAPE_ROUNDS {
        let mut completed = Vec::new();
        for &owner in &pending {
            let item = classes.get(owner);
            let shape = if enums.contains_key(owner) || records.contains_key(owner) {
                Err("already has a native JVM value shape".into())
            } else if let Some(class) = item.filter(|class| class.concrete) {
                if explicit.contains(owner) {
                    java_bean(owner, class, enums, records)
                } else {
                    kotlin_value(owner, class, metadata.expect("annotations supplied Kotlin classes"), enums, records)
                }
            } else {
                Err("expected a selected public, concrete class".into())
            };
            let shape = shape.and_then(|shape| {
                if shape.fields.iter().map(|(_, ty)| ty.value_nodes()).sum::<usize>() > 256 {
                    Err("JVM value shape exceeds the recursive node limit".into())
                } else {
                    Ok(shape)
                }
            });
            match shape {
                Ok(mut shape) => {
                    let stem = owner.rsplit('.').next().unwrap();
                    let mut name = format!("Jvm{stem}");
                    let mut salt = 0;
                    while !names.insert(name.clone()) {
                        name = format!("JvmValue{salt}_{stem}");
                        salt += 1;
                    }
                    shape.name = name;
                    records.insert(owner.to_string(), shape);
                    failed.remove(owner);
                    completed.push(owner);
                }
                Err(reason) => {
                    failed.insert(owner, reason);
                }
            }
        }
        if completed.is_empty() {
            break;
        }
        for owner in completed {
            pending.remove(owner);
        }
    }
    let mut notes = Vec::new();
    for (class, why) in failed {
        if explicit.contains(class) {
            return Err(format!("Cannot bind Maven Java bean {class}: {why}"));
        }
        notes.push(format!("Skipped Kotlin data-class value shape {class}: {why}"));
    }
    Ok(notes)
}

pub(super) fn writers(records: &BTreeMap<String, JvmRecord>) -> String {
    let mut output = String::new();
    for (n, (owner, shape)) in records.iter().enumerate() {
        writeln!(output, "        }} else if (value instanceof {owner} data{n}) {{").unwrap();
        output.push_str("            out.append('{');\n");
        for (i, (field, _)) in shape.fields.iter().enumerate() {
            if i > 0 {
                output.push_str("            out.append(',');\n");
            }
            let accessor = shape.getters.get(i).unwrap_or(field);
            writeln!(
                output,
                "            write(\"{field}\", out, depth + 1);\n            out.append(':');\n            write(data{n}.{accessor}(), out, depth + 1);"
            ).unwrap();
        }
        output.push_str("            out.append('}');\n");
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beans_require_exact_symmetric_properties() {
        let dump = "public final class demo.Bean {\n\
            public demo.Bean();\n\
            descriptor: ()V\n\
            public java.util.List<java.lang.Long> getNumbers();\n\
            descriptor: ()Ljava/util/List;\n\
            public void setNumbers(java.util.List<java.lang.String>);\n\
            descriptor: (Ljava/util/List;)V\n\
            }\n";
        let result = append_values(dump, &BTreeMap::new(), &mut BTreeMap::new(), None, &["demo.Bean".into()]);
        assert!(result.unwrap_err().contains("getter/setter types differ"));
    }

    #[test]
    fn bean_bindings_preserve_boolean_and_standard_acronym_property_names() {
        let dump = "public final class demo.Bean {\n\
            public demo.Bean();\n\
            descriptor: ()V\n\
            public java.lang.String getURL();\n\
            descriptor: ()Ljava/lang/String;\n\
            public void setURL(java.lang.String);\n\
            descriptor: (Ljava/lang/String;)V\n\
            public boolean isReady();\n\
            descriptor: ()Z\n\
            public void setReady(boolean);\n\
            descriptor: (Z)V\n\
            }\n";
        let mut records = BTreeMap::new();
        append_values(dump, &BTreeMap::new(), &mut records, None, &["demo.Bean".into()]).unwrap();
        let bound = &records["demo.Bean"];
        assert_eq!(bound.fields.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["URL", "ready"]);
        assert_eq!(bound.getters, ["getURL", "isReady"]);
        assert_eq!(bound.setters, ["setURL", "setReady"]);
        assert!(writers(&records).contains("write(data0.isReady(), out, depth + 1);"));
    }
}
