use super::{Member, Ty, ct_string};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

const HEADER: &str = r#"
use kotlin.{CallError, Session}

priv struct JvmReleaseRequest : Serialize { arg0: i64 }
priv struct JvmReleaseValue : Deserialize { value: bool }
priv struct JvmReleaseReply : Deserialize { success: Option<JvmReleaseValue>, failure: Option<JvmFault> }

priv fn release_jvm_handle(session: &mut Session, id: i64): Result<()> {
    let request = JvmReleaseRequest { arg0: id }
    let reply = session.invoke<JvmReleaseRequest, JvmReleaseReply>("release", &request)?
    if let Option.Some(failure) = reply.failure {
        return Result.Err(JvmCallError.Exception { type_name: failure.type_name, description: failure.description })
    }
    if let Option.Some(success) = reply.success {
        if success.value { return Result.Ok(()) }
    }
    Result.Err(JvmCallError.InvalidReply)
}

"#;
const FOOTER: &str = r#"
    /// Closes an AutoCloseable resource and invalidates this handle. Idempotent.
    fn close(&mut self, session: &mut Session): Result<()> {
        if self.id == 0 { return Result.Ok(()) }
        if self.owner != session.identity() { return Result.Err(CallError.WrongSession) }
        let id = self.id
        self.id = 0
        release_jvm_handle(session, id)
    }
}

"#;

#[derive(Default)]
pub(super) struct Scope {
    methods: BTreeMap<String, (BTreeSet<String>, String)>,
}

impl Scope {
    pub(super) fn header(source: &mut String, types: &BTreeMap<String, String>, java: &str, adapter: &str) {
        source.push_str(HEADER);
        source.push_str("/// Opens a managed JVM for this dependency and bounds each exchange.\n");
        source.push_str("fn open_session(time_limit: Duration): Result<Session> {\n");
        writeln!(source, "    let module = Module.new({}, {})?", ct_string(java), ct_string(adapter)).unwrap();
        source.push_str("    module.open_session(time_limit)\n}\n\n");
        for name in types.values() {
            writeln!(
                source, "/// A JVM-owned object, valid only in the session that constructed it.\nstruct {name} {{\n    priv id: i64,\n    priv owner: String,\n}}\n"
            ).unwrap();
        }
    }

    pub(super) fn method(
        &mut self,
        source: &mut String,
        member: &Member,
        owner: &str,
        adapter: &str,
        index: usize,
    ) -> String {
        let (names, methods) = self.methods.entry(owner.into()).or_default();
        let preferred = if member.constructor { "open".into() } else { super::snake(&member.name) };
        let available = (member.constructor || !matches!(preferred.as_str(), "open" | "close"))
            && carrot_syntax::token::TokenKind::keyword(&preferred).is_none();
        let name = if available && names.insert(preferred.clone()) {
            preferred
        } else {
            (0..).map(|salt| format!("jvm_{index}_{salt}_{preferred}")).find(|name| names.insert(name.clone())).unwrap()
        };

        let mut args = Vec::new();
        let mut parameters = Vec::new();
        let mut fields = Vec::new();
        if !member.constructor {
            args.push("receiver: i64".to_string());
            fields.push("receiver: self.id".to_string());
            parameters.push("&self".to_string());
        }
        parameters.push("session: &mut Session".to_string());
        for (i, (kind, argument)) in member.args.iter().zip(&member.names).enumerate() {
            args.push(format!("arg{i}: {}", kind.carrot()));
            if matches!(kind, Ty::String) {
                parameters.push(format!("{argument}: str"));
                fields.push(format!("arg{i}: {argument}.to_string()"));
            } else {
                parameters.push(format!("{argument}: {}", kind.carrot()));
                fields.push(format!("arg{i}: {argument}"));
            }
        }
        if args.is_empty() {
            args.push("noop: bool".into());
            fields.push("noop: false".into());
        }
        let packet = format!("JvmArgs{index}");
        let result = if member.constructor { owner.to_string() } else { member.result.carrot() };
        let reply_value = if member.constructor {
            "i64"
        } else if matches!(member.result, Ty::Unit) {
            "bool"
        } else {
            &result
        };

        writeln!(source, "priv struct {packet} : Serialize {{ {} }}", args.join(", ")).unwrap();
        writeln!(source, "priv struct JvmValue{index} : Deserialize {{ value: {reply_value} }}").unwrap();
        writeln!(source, "priv struct JvmReply{index} : Deserialize {{ success: Option<JvmValue{index}>, failure: Option<JvmFault> }}\n").unwrap();
        writeln!(methods, "    /// JVM API: \x60{}\x60 ({}).", member.signature, member.class).unwrap();
        writeln!(methods, "    fn {name}({}): Result<{result}> {{", parameters.join(", ")).unwrap();
        if member.constructor {
            writeln!(
                methods,
                "        if !session.adapter_is({}) {{ return Result.Err(CallError.WrongSession) }}",
                ct_string(adapter)
            )
            .unwrap();
        } else {
            methods.push_str(
                "        if self.owner != session.identity() { return Result.Err(CallError.WrongSession) }\n\
                         if self.id == 0 { return Result.Err(CallError.StaleHandle) }\n",
            );
        }
        writeln!(methods, "        let request = {packet} {{ {} }}", fields.join(", ")).unwrap();
        writeln!(methods, "        let reply = session.invoke<{packet}, JvmReply{index}>(\"op_{index}\", &request)?")
            .unwrap();
        methods.push_str(
            "        if let Option.Some(failure) = reply.failure {\n\
                         return Result.Err(JvmCallError.Exception { type_name: failure.type_name, description: failure.description })\n\
                     }\n",
        );
        let args = member
            .args
            .iter()
            .enumerate()
            .map(|(i, ty)| ty.argument(&format!("args.get(\"arg{i}\")")))
            .collect::<Vec<_>>()
            .join(", ");
        let operation = if member.constructor {
            writeln!(methods, "        if let Option.Some(success) = reply.success {{ return Result.Ok({owner} {{ id: success.value, owner: session.identity().to_string() }}) }}").unwrap();
            format!("            case \"op_{index}\" -> requireHandles(handles).add(new {}({args}));", member.class)
        } else {
            let receiver = format!("requireHandles(handles).get(args.get(\"receiver\"), {}.class)", member.class);
            let expression = if member.field {
                format!("{receiver}.{}", member.name)
            } else {
                super::java_invocation(&receiver, &member.name, &args, member.continuation.as_deref())
            };
            if matches!(member.result, Ty::Unit) {
                methods.push_str("        if let Option.Some(success) = reply.success { if success.value { return Result.Ok(()) } }\n");
                format!("            case \"op_{index}\" -> {{ {expression}; yield true; }}")
            } else {
                methods.push_str(
                    "        if let Option.Some(success) = reply.success { return Result.Ok(success.value) }\n",
                );
                format!("            case \"op_{index}\" -> {expression};")
            }
        };
        methods.push_str("        Result.Err(JvmCallError.InvalidReply)\n    }\n\n");
        operation
    }

    pub(super) fn end(self, source: &mut String) {
        for (owner, (_, methods)) in self.methods {
            writeln!(source, "{owner} {{").unwrap();
            source.push_str(&methods);
            source.push_str(FOOTER);
        }
    }
}
