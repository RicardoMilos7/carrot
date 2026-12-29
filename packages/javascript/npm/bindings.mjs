/** A conservative declaration reader. It never imports JavaScript or TypeScript package code. */
const ident = /^[A-Za-z_][A-Za-z0-9_]*$/;
const reserved = new Set("any as assert bench break c const continue defer else enum error extern false for fn if impl in interface is js let loop match mut orelse own priv return self Self static struct test trait true type unsafe use where while".split(" "));
const primitive = {string: "String", number: "f64", boolean: "bool", Uint8Array: "List<u8>", ArrayBuffer: "List<u8>"};
const MAX_TEXT = 2 * 1024 * 1024;
const MAX_TOKENS = 100_000;
const MAX_ITEMS = 2048;

export function declarationName(name) {
  if (!ident.test(name)) return null;
  return reserved.has(name) ? name + "_" : name;
}

function tokens(text) {
  if (typeof text !== "string" || text.length > MAX_TEXT) throw new Error("npm declaration exceeds the binding limit");
  const out = [];
  let pos = 0, line = 1, lineStart = 0, docs = "";
  const scan = /\s+|\/\*[^]*?\*\/|\/\/[^\n]*|"(?:[^"\\]|\\[^])*"|'(?:[^'\\]|\\[^])*'|`(?:[^`\\]|\\[^])*`|\.\.\.|=>|[A-Za-z_$][\w$]*|\d+(?:\.\d+)?|./gy;
  for (;;) {
    scan.lastIndex = pos;
    const m = scan.exec(text);
    if (!m) break;
    const value = m[0];
    const start = line, column = pos - lineStart + 1;
    for (let i = 0; i < value.length; i++) if (value[i] === "\n") { line++; lineStart = pos + i + 1; }
    pos = scan.lastIndex;
    if (/^\s/.test(value) || value.startsWith("//")) continue;
    if (value.startsWith("/*")) {
      if (value.startsWith("/**")) {
        docs = value.slice(3, -2).split("\n").map(x => x.trim().replace(/^\*\s?/, ""))
          .filter(Boolean).join("\n").slice(0, 2048);
      }
      continue;
    }
    out.push({value, line: start, column, docs});
    docs = "";
    if (out.length > MAX_TOKENS) throw new Error("npm declaration exceeds the token limit");
  }
  if (pos !== text.length) throw new Error("Invalid npm declaration text");
  return out;
}

const pair = {"(": ")", "[": "]", "{": "}", "<": ">"};
const isOpening = x => Object.hasOwn(pair, x);
const trim = xs => xs.map(x => x.value).join(" ");
function split(xs, delimiter) {
  const groups = [[]], stack = [];
  for (const x of xs) {
    if (isOpening(x.value)) stack.push(pair[x.value]);
    else if (stack.at(-1) === x.value) stack.pop();
    if (stack.length > 64) throw new Error("npm declaration nesting is too deep");
    if (stack.length === 0 && delimiter.includes(x.value)) groups.push([]);
    else groups.at(-1).push(x);
  }
  return groups;
}
function block(xs, at) {
  const stack = [];
  for (let i = at; i < xs.length; i++) {
    const x = xs[i].value;
    if (isOpening(x)) stack.push(pair[x]);
    else if (stack.at(-1) === x) stack.pop();
    if (stack.length > 64) throw new Error("npm declaration nesting is too deep");
    if (!stack.length) return [xs.slice(at + 1, i), i + 1];
  }
  throw new Error("Unbalanced npm declaration block");
}

function rawType(ts) {
  if (ts.length > 256) return null;
  const alternatives = split(ts, ["|"]);
  if (alternatives.length > 1) {
    const values = alternatives.filter(x => !["null", "undefined"].includes(trim(x)));
    if (values.length === 1 && values.length !== alternatives.length) {
      const t = rawType(values[0]);
      return t ? {kind: "option", item: t} : null;
    }
    return null;
  }
  const name = trim(ts);
  if (Object.hasOwn(primitive, name)) return {kind: name};
  if (name === "void" || name === "undefined" || name === "null") return {kind: "void"};
  if (ts.at(-1)?.value === "]" && ts.at(-2)?.value === "[") {
    const t = rawType(ts.slice(0, -2));
    return t ? {kind: "array", item: t} : null;
  }
  if (ts.length > 3 && ts[1]?.value === "<" && ts.at(-1)?.value === ">" &&
      ["Array", "ReadonlyArray", "Promise"].includes(ts[0].value)) {
    const t = rawType(ts.slice(2, -1));
    return t ? {kind: ts[0].value === "Promise" ? "promise" : "array", item: t} : null;
  }
  return ident.test(name) ? {kind: "named", name} : null;
}

function parameters(ts) {
  const args = [];
  for (const p of split(ts, [","])) {
    if (!p.length) continue;
    const name = p[0].value;
    const optional = p[1]?.value === "?";
    const colon = optional ? 2 : 1;
    if (!declarationName(name) || p[colon]?.value !== ":" || args.some(a => a.name === name)) return null;
    let type = rawType(p.slice(colon + 1));
    if (!type && !optional) return null;
    if (type && optional && type.kind !== "option") type = {kind: "option", item: type};
    args.push({name, type, optional});
  }
  return args.length <= 64 ? args : null;
}

function genericChoices(tokens) {
  // Specialize a closed primitive bound rather than claiming the entire TS
  // generic/conditional type system is representable on the JSON bridge.
  const name = tokens[0]?.value;
  if (!ident.test(name ?? "") || tokens[1]?.value !== "extends") return null;
  const variants = split(tokens.slice(2), ["|"]).map(trim);
  if (!variants.length || variants.length > 3 || variants.some(v => !["string","number","boolean"].includes(v))) return null;
  return [...new Set(variants)].map(kind => new Map([[name,{kind}]]));
}

const classModifiers = new Set(["public","private","protected","static","readonly","abstract","override","declare"]);

function memberEnd(items, at) {
  const stack = [];
  for (let i=at+1; i<items.length; i++) {
    const value = items[i].value;
    if (!stack.length) {
      if (value === ";") return i;
      const before = items[i-1];
      if (items[i].line > before.line && (classModifiers.has(value) ||
          ident.test(value) && ["(","?",":"].includes(items[i+1]?.value))) return i;
    }
    if (isOpening(value)) stack.push(pair[value]);
    else if (value === stack.at(-1)) stack.pop();
    if (stack.length > 64) throw new Error("npm class member declaration nesting is too deep");
  }
  return items.length;
}

function classMembers(items, origin) {
  const constructors = [], methods = [];
  for (let i = 0; i < items.length;) {
    let at = i, blocked = false;
    while (classModifiers.has(items[at]?.value)) {
      blocked ||= items[at].value !== "public";
      at++;
    }
    const token = items[at];
    if (!token) break;
    const end = memberEnd(items,at);
    let next = end + (items[end]?.value === ";" ? 1 : 0);
    // Unrecognized fields or signatures never become callable JavaScript.
    if (items[at+1]?.value === "(") {
      const [input,after] = block(items,at+1);
      const args = parameters(input);
      if (token.value === "constructor") constructors.push(blocked ? null : args);
      else if (!blocked && args && items[after]?.value === ":" && declarationName(token.value)) {
        const result = rawType(items.slice(after+1,end));
        const first = items[i];
        methods.push({js:token.value,args,result,docs:first.docs || token.docs,
          origin:{file:origin.file,line:token.line,column:token.column}});
      }
    } else if (token.value === "constructor") constructors.push(null);
    if (next <= i) next = i+1;
    i = next;
  }
  return {constructors,methods};
}

function signatureSuffix(args) {
  function tag(type) {
    if (type.kind === "record") return declarationName(type.name);
    if (type.kind === "array" || type.kind === "option") return type.kind + "_" + tag(type.item);
    if (type.kind === "Uint8Array" || type.kind === "ArrayBuffer") return "bytes";
    return type.kind;
  }
  return args.length ? args.map(arg => tag(arg.type) + (arg.optional ? "_default" : "")).join("_") : "no_args";
}

function structFields(ts) {
  const fields = [];
  for (let bits of split(ts, [";", ","])) {
    if (!bits.length) continue;
    if (bits[0].value === "readonly") bits = bits.slice(1);
    const name = bits[0]?.value;
    const optional = bits[1]?.value === "?";
    const colon = optional ? 2 : 1;
    if (!name || !declarationName(name) || reserved.has(name) || bits[colon]?.value !== ":" ||
        fields.some(x => x.name === name)) return null;
    let type = rawType(bits.slice(colon + 1));
    if (!type && !optional) return null;
    if (type && optional && type.kind !== "option") type = {kind: "option", item: type};
    fields.push({name, type, optional, line: bits[0].line, column: bits[0].column, docs: bits[0].docs});
  }
  return fields.length <= 128 ? fields : null;
}

function statementEnd(xs, at) {
  const stack = [];
  for (let i = at; i < xs.length; i++) {
    const v = xs[i].value;
    if (!stack.length && v === ";") return i;
    if (!stack.length && i > at && ["export", "declare", "import"].includes(v) && xs[i].line > xs[i-1].line) return i;
    if (isOpening(v)) stack.push(pair[v]);
    else if (v === stack.at(-1)) stack.pop();
    if (stack.length > 64) throw new Error("npm declaration nesting is too deep");
  }
  return xs.length;
}

function namedImports(items) {
  const names = [];
  for (let part of split(items, [","])) {
    if (part[0]?.value === "type" && part.length > 1 && part[1]?.value !== "as") part = part.slice(1);
    if (ident.test(part[0]?.value ?? "") && (part.length === 1 || part.length === 3 &&
      part[1].value === "as" && ident.test(part[2].value))) {
      names.push([part[0].value,part[2]?.value ?? part[0].value]);
    }
  }
  return names;
}

export function declarations(text, {path = "index.d.ts", resolveTypes = () => ({linked:new Map(),linkedClasses:new Map()})} = {}) {
  const xs = tokens(text), notes = [], functions = [], records = new Map(), aliases = new Map(), reexports = [], typeImports = [], classDeclarations = [];
  const exportedAssignments = new Map(), publicTypes = new Map(), merged = new Set();
  const note = (line, name, reason) => notes.push(`${path}:${line}: ${name}: ${reason}`);
  let exportEqual;
  function collect(items, prefix = [], nested = false) {
    if (prefix.length > 8) throw new Error("npm namespace nesting is too deep");
    for (let i = 0; i < items.length;) {
      const first = items[i];
      let exported = nested, defaultExport = false, typeOnly = false;
      if (first.value === "import") {
        let start = i + 1;
        if (items[start]?.value === "type" && items[start+1]?.value !== "from") start++;
        const names = [];
        if (ident.test(items[start]?.value ?? "") && !["from","type"].includes(items[start].value)) {
          names.push(["default",items[start++].value]);
          if (items[start]?.value === ",") start++;
        }
        if (items[start]?.value === "{") {
          const [members,next] = block(items,start);
          names.push(...namedImports(members));
          start = next;
        }
        if (prefix.length === 0 && names.length && items[start]?.value === "from") {
          typeImports.push({token:items[start+1]?.value,names,line:first.line});
          i = start + 2 + (items[start+2]?.value === ";" ? 1 : 0);
        } else {
          const end = statementEnd(items,i+1);
          i = end + (items[end]?.value === ";" ? 1 : 0);
        }
        continue;
      }
      if (first.value === "export") {
        exported = true;
        i++;
        if (items[i]?.value === "default") { defaultExport = true; i++; }
        if (items[i]?.value === "=") {
          if (prefix.length === 0) exportEqual = items[i + 1]?.value;
          i = statementEnd(items, i) + 1;
          continue;
        }
        if (defaultExport && ident.test(items[i]?.value ?? "") && !["class","abstract","function","interface"].includes(items[i].value) &&
          (!items[i+1] || items[i+1].value === ";" || items[i+1].line > items[i].line)) {
          exportedAssignments.set(items[i].value,"default");
          i += 1 + (items[i+1]?.value === ";" ? 1 : 0);
          continue;
        }
        if (items[i]?.value === "type" && ["{","*"].includes(items[i+1]?.value)) { typeOnly = true; i++; }
        if (items[i]?.value === "{") {
          const [members, next] = block(items, i);
          const names = namedImports(members);
          if (items[next]?.value === "from") {
            if (prefix.length === 0) reexports.push({token: items[next + 1]?.value, names, line:first.line,typeOnly});
            i = next + 2 + (items[next+2]?.value === ";" ? 1 : 0);
          } else {
            for (const [original, exported] of names) {
              if (typeOnly) publicTypes.set(exported,original);
              else exportedAssignments.set(original,exported);
            }
            i = next + (items[next]?.value === ";" ? 1 : 0);
          }
          continue;
        }
      }
      if (items[i]?.value === "declare") i++;
      const kind = items[i]?.value;
      const nameToken = items[i + 1];
      if (!nameToken) break;
      const name = nameToken.value;
      const local = [...prefix, name];
      const origin = {line: nameToken.line, column: nameToken.column, file: path, docs: first.docs || items[i].docs || ""};
      if (kind === "namespace" || kind === "module" || kind === "interface" || kind === "class" || kind === "enum") {
        let start = i + 2;
        while (start < items.length && !["{", ";"].includes(items[start].value)) start++;
        if (items[start]?.value !== "{") { i = start + 1; continue; }
        const [inner, next] = block(items, start);
        if ((kind === "namespace" || kind === "module") && ident.test(name)) collect(inner, local, true);
        else if (kind === "interface" && start === i + 2 && prefix.length === 0 && declarationName(name)) {
          const fields = structFields(inner);
          if (fields && !records.has(name) && !merged.has(name)) {
            records.set(name, {name, fields, ...origin});
            if (exported) publicTypes.set(defaultExport ? "default" : name,name);
          }
          else {
            merged.add(name);
            records.delete(name);
            if (exported) note(first.line, name, "merged, inherited, or non-structural interface skipped");
          }
        } else if (kind === "class" && prefix.length === 0 && start === i + 2 && declarationName(name)) {
          classDeclarations.push({name,exported,defaultExport,origin,...classMembers(inner,origin)});
        } else if (exported) note(first.line, local.join("."), `unsupported ${kind} declaration`);
        i = next;
        continue;
      }
      if (kind === "function" || kind === "const" || kind === "let" || kind === "var" || kind === "type") {
        const end = statementEnd(items, i + 2);
        let args = [], type = null, reason = "unrepresentable signature", constant = kind !== "function";
        let choices = [new Map()];
        if (kind === "function") {
          let start = i + 2;
          if (items[start]?.value === "<") {
            const [generic,next] = block(items,start);
            choices = genericChoices(generic);
            start = next;
            if (!choices) reason = "generic declaration is not a closed primitive bound";
          }
          if (choices && items[start]?.value === "(") {
            const [argsRaw,next] = block(items,start);
            args = parameters(argsRaw);
            if (items[next]?.value === ":") type = rawType(items.slice(next + 1,end));
          }
        } else if (kind === "const" && items[i + 2]?.value === ":") {
          if (items[i + 3]?.value === "(") {
            const [argsRaw,next] = block(items,i + 3);
            if (items[next]?.value === "=>") {
              args = parameters(argsRaw);
              type = rawType(items.slice(next + 1,end));
              constant = false;
            }
          } else type = rawType(items.slice(i + 3, end));
        } else if (kind === "type" && items[i + 2]?.value === "=" && prefix.length === 0 && declarationName(name)) {
          const body = items.slice(i + 3, end);
          if (body[0]?.value === "{" && body.at(-1)?.value === "}") {
            const fields = structFields(body.slice(1, -1));
            if (fields && !merged.has(name) && !records.has(name)) records.set(name, {name, fields, ...origin});
            else { merged.add(name); records.delete(name); }
          } else {
            const v = rawType(body);
            if (v) aliases.set(name, v);
          }
          if (exported) {
            if (!records.has(name) && !aliases.has(name)) note(first.line, name, "unsupported type alias");
            else publicTypes.set(defaultExport ? "default" : name,name);
          }
        }
        if (kind !== "type") {
          functions.push({local, name, exported, defaultExport, args, type, reason, constant, choices, ...origin});
        }
        i = end + (items[end]?.value === ";" ? 1 : 0);
        continue;
      }
      if (kind === "*" && items[i+1]?.value === "from" && prefix.length === 0) {
        reexports.push({token: items[i + 2]?.value, names:null, line:first.line,typeOnly});
        i += 3 + (items[i+3]?.value === ";" ? 1 : 0);
        continue;
      }
      if (kind === "*") note(first.line, "re-exports", "namespace-star exports need an explicit adapter");
      if (kind === "import" || kind === "*" || kind === "{") { i = statementEnd(items, i + 1) + 1; continue; }
      i += 1;
    }
  }
  collect(xs);
  const {linked:imported,linkedClasses} = resolveTypes(typeImports);

  function mapped(t, seen = new Set(), substitutions = new Map()) {
    if (!t) return null;
    if (Object.hasOwn(primitive, t.kind) || t.kind === "void") return t;
    if (t.kind === "named") {
      if (substitutions.has(t.name)) return substitutions.get(t.name);
      if (seen.has(t.name) || seen.size > 24) return null;
      const next = new Set(seen).add(t.name);
      if (aliases.has(t.name)) return mapped(aliases.get(t.name), next);
      const record = records.get(t.name);
      if (!record) return merged.has(t.name) ? null : imported.get(t.name) ?? null;
      const fields = record.fields.map(f => ({...f, type: mapped(f.type, next)}));
      if (fields.some(f => !f.type || containsVoid(f.type))) return null;
      return {kind: "record", name: record.name, fields, docs: record.docs,
        origin: {file: record.file, line: record.line, column: record.column}};
    }
    const inner = mapped(t.item, seen, substitutions);
    if (!inner || (t.kind !== "promise" && (containsVoid(inner) || inner.kind === "promise"))) return null;
    return {kind: t.kind, item: inner};
  }

  const candidates = [], overloads = new Map();
  for (const f of functions) {
    const path = f.local.join(".");
    overloads.set(path, (overloads.get(path) ?? 0) + (f.choices?.length ?? 1));
  }
  for (const f of functions) {
    if (!f.exported && f.local.length === 1 && !exportedAssignments.has(f.name) && exportEqual !== f.name) continue;
    const path = f.defaultExport || f.local[0] === exportEqual ? ["default", ...f.local.slice(1)] :
      [exportedAssignments.get(f.local[0]) ?? f.local[0], ...f.local.slice(1)];
    const base = declarationName(f.defaultExport || path.length === 1 && f.local[0] === exportEqual ? f.name : path.join("_"));
    const count = overloads.get(f.local.join("."));
    if (!base || ["npm_entry_path", "npm_module", "npm_runtime_entry_path", "NpmPending", "poll_npm_ticket"].includes(base) || !f.choices) {
      note(f.line, f.local.join("."), f.reason);
      continue;
    }
    for (const substitutions of f.choices) {
      let args = f.args?.map(a => ({...a, type: mapped(a.type, new Set(), substitutions)}));
      const result = mapped(f.type, new Set(), substitutions);
      const unsupported = args?.findIndex(a => !a.type || containsVoid(a.type) || a.type.kind === "promise");
      if (unsupported >= 0 && args.slice(unsupported).every(a => a.optional)) {
        // A shorter TypeScript call omits these slots entirely (not explicit null).
        // Keep only the safe prefix, never represent callbacks as empty records.
        note(f.line, f.local.join("."), "unrepresentable optional suffix omitted; shorter arity available");
        args = args.slice(0, unsupported);
      } else if (unsupported >= 0) {
        args = null;
      }
      if (!result || !args) {
        note(f.line, f.local.join("."), f.reason);
        continue;
      }
      const suffix = count > 1 ? signatureSuffix(args) : null;
      const name = suffix ? base + "_" + suffix : base;
      if (name.length > 128) {
        note(f.line, f.local.join("."), "generated declaration name is too long");
        continue;
      }
      const doc = [f.docs, suffix ? "TypeScript overload of `" + path.join(".") + "`." : ""].filter(Boolean).join("\n");
      candidates.push({name, path, args, suffix, result:result.kind === "promise" ? result.item : result,
        constant:f.constant, docs:doc, origin:{file:f.file,line:f.line,column:f.column}});
      if (candidates.length > MAX_ITEMS) throw new Error("npm declaration exposes too many bindings");
    }
  }
  const occurrences = new Map();
  for (const item of candidates) occurrences.set(item.name, (occurrences.get(item.name) ?? 0) + 1);
  const items = candidates.filter(item => {
    if (occurrences.get(item.name) === 1) return true;
    note(item.origin.line, item.name, "indistinguishable overload or binding collision; use an explicit adapter");
    return false;
  });
  const classes = [];
  const occupied = new Set(items.map(item => item.name));
  for (const candidate of classDeclarations) {
    if (!candidate.exported && !exportedAssignments.has(candidate.name) && exportEqual !== candidate.name) continue;
    const selected = exportedAssignments.get(candidate.name);
    const name = declarationName(selected === "default" ? candidate.name : selected ?? candidate.name);
    const slot = candidate.defaultExport || exportEqual === candidate.name ? "default" : exportedAssignments.get(candidate.name) ?? candidate.name;
    if (!name || name.length > 72 || ["NpmPending","npm_entry_path","npm_module","npm_runtime_entry_path"].includes(name) || occupied.has(name)
        || occupied.has(name + "Pending") || occupied.has(name + "Handle") || records.has(candidate.name) || classes.length >= 32) {
      note(candidate.origin.line,candidate.name,"unsupported or colliding browser class declaration");
      continue;
    }
    const mappedArgs = args => args?.map(a => ({...a,type:mapped(a.type)}));
    const validArgs = args => args && args.every(a => a.type && !containsVoid(a.type) && a.type.kind !== "promise");
    const construct = candidate.constructors.length === 0 ? [] : candidate.constructors.length === 1 ?
      mappedArgs(candidate.constructors[0]) : null;
    if (!validArgs(construct)) {
      note(candidate.origin.line,candidate.name,"browser class constructor requires an explicit adapter");
      continue;
    }
    const used = new Set(), methods = [];
    const counts = new Map();
    for (const method of candidate.methods) counts.set(method.js,(counts.get(method.js) ?? 0)+1);
    for (const method of candidate.methods) {
      const name = declarationName(["new","dispose"].includes(method.js) ? "js_" + method.js : method.js);
      const args = mappedArgs(method.args);
      const result = mapped(method.result);
      if (!name || name.length > 72 || used.has(name) || counts.get(method.js) !== 1 || !validArgs(args) || !result) {
        note(method.origin.line,candidate.name + "." + method.js,"unsupported class method signature");
        continue;
      }
      used.add(name);
      methods.push({...method,name,args,result:result.kind === "promise" ? result.item : result});
      if (methods.length >= 64) break;
    }
    if (!methods.length) continue;
    occupied.add(name);
    occupied.add(name + "Pending");
    occupied.add(name + "Handle");
    classes.push({name,slot,construct,methods,origin:candidate.origin});
  }
  for (const [importedName,exported] of exportedAssignments) {
    const cls = linkedClasses.get(importedName);
    const name = declarationName(exported === "default" ? cls?.name : exported);
    if (!cls || !name || name.length > 72 || occupied.has(name) || occupied.has(name+"Pending") ||
        occupied.has(name+"Handle") || records.has(name) || classes.length >= 32) continue;
    classes.push({...cls,name,slot:exported});
    occupied.add(name);
    occupied.add(name+"Pending");
    occupied.add(name+"Handle");
  }
  const registered = new Map();
  const collectRecords = t => {
    if (t.kind === "record" && !registered.has(t.name)) {
      registered.set(t.name, t);
      t.fields.forEach(x => collectRecords(x.type));
    } else if (t.item) collectRecords(t.item);
  };
  items.forEach(item => { item.args.forEach(a => collectRecords(a.type)); collectRecords(item.result); });
  for (const cls of classes) {
    cls.construct.forEach(arg => collectRecords(arg.type));
    cls.methods.forEach(method => {method.args.forEach(arg => collectRecords(arg.type)); collectRecords(method.result);});
  }
  // Expose published types and re-export aliases and retain their real record locations.
  for (const [original,exported] of exportedAssignments) publicTypes.set(exported,original);
  const types = new Map();
  for (const [exported,original] of publicTypes) {
    const value = mapped({kind:"named",name:original});
    if (value) {
      collectRecords(value);
      types.set(exported,value);
    }
  }
  return {items, records:[...registered.values()], notes:[...new Set(notes)].sort(), reexports, types, classes};
}

function containsVoid(t) {
  return t.kind === "void" || (t.item && containsVoid(t.item));
}
function ctType(t) {
  if (Object.hasOwn(primitive, t.kind)) return primitive[t.kind];
  if (t.kind === "record") return declarationName(t.name);
  if (t.kind === "array") return `List<${ctType(t.item)}>`;
  if (t.kind === "option") return `Option<${ctType(t.item)}>`;
  if (t.kind === "void") return "Option<u8>"; // Transport's JSON null; discarded by callers if desired.
  throw new Error("Unknown npm binding type");
}

function ctLiteral(text) {
  // All generated operation/import names are identifiers. Path values are
  // separately quoted and escaped so a local filesystem name cannot add code.
  if (/[\u0000-\u001f\u007f]/.test(text)) throw new Error("Control character in npm generated path");
  return JSON.stringify(text.replaceAll("{", "{{").replaceAll("}", "}}"));
}

function browserClass(out, alias, cls) {
  const name = cls.name;
  const pending = name + "Pending";
  const handle = name + "Handle";
  const prefix = "npm." + alias + "." + name;
  const params = args => args.map(a => declarationName(a.name) + ": " + ctType(a.type) + (a.optional ? " = Option.None" : "")).join(", ");
  function jsonArgs(args) {
    out.push('        let mut args = "[".to_string()');
    for (const [i,a] of args.entries()) {
      if (i) out.push('        args.push_str(",")');
      out.push("        args.push_str(json.to_string(&" + declarationName(a.name) + ")?.as_str())");
    }
    out.push('        args.push_str("]")');
  }
  for (const description of cls.origin.docs.split("\n").filter(Boolean)) out.push("/// " + description.replaceAll("`", "'"));
  out.push("/// Owned, instance-local JavaScript object. Dispose drops its private capability.",
    "struct " + name + " {", "    priv token: [u8; 20],", "    priv valid: bool,", "}", "",
    "/// Detached instance capability for bridging separate Wasm entries without global destructors.",
    "/// Attach or dispose explicitly; an abandoned handle lives until the Wasm instance closes.",
    "struct " + handle + " {", "    priv token: [u8; 20],", "}", "",
    handle + " {",
    "    fn attach(self): " + name + " { " + name + " { token: self.token, valid: true } }",
    "    fn dispose(self): Result<()> { let mut object = self.attach(); object.dispose() }",
    "}", "",
    "struct " + pending + " {", "    priv pending: Pending,", "}", "",
    pending + " {", "    fn ticket_id(&self): i32 { self.pending.id() }",
    "    fn detach(&mut self): Ticket { self.pending.detach() }",
    "    fn poll(&mut self): Result<Option<" + name + ">> {",
    "        " + name + ".decode(self.pending.poll_bytes()?)",
    "    }", "}", "",
    "fn poll_" + name + "_ticket(ticket: Ticket): Result<Option<" + name + ">> {",
    "    " + name + ".decode(ticket.poll_bytes()?)", "}", "",
    name + " {",
    "    fn new(" + params(cls.construct) + "): Result<" + pending + "> {");
  jsonArgs(cls.construct);
  out.push("        let pending = request_text(" + ctLiteral(prefix + ".new") + ", args.as_str())?",
    "        Result.Ok(" + pending + " { pending })", "    }", "",
    "    priv fn decode(result: Option<List<u8>>): Result<Option<" + name + ">> {",
    "        if let Option.Some(bytes) = result {",
    "            if bytes.len() != 20 { return Result.Err(JsError.InvalidObject) }",
    "            let mut token: [u8; 20] = [0; 20]",
    "            for index in 0..20 { token[index as usize] = bytes[index as usize] }",
    "            return Result.Ok(Option.Some(" + name + " { token, valid: true }))",
    "        }",
    "        Result.Ok(Option.None)", "    }", "");
  for (const m of cls.methods) {
    for (const description of m.docs.split("\n").filter(Boolean)) out.push("    /// " + description.replaceAll("`", "'"));
    out.push("    /// npm declaration: " + m.origin.file + ":" + m.origin.line + ".",
      "    fn " + m.name + "(&self" + (m.args.length ? ", " + params(m.args) : "") + "): Result<NpmPending<" + ctType(m.result) + ">> {",
      "        if !self.valid { return Result.Err(JsError.InvalidObject) }");
    jsonArgs(m.args);
    out.push("        let mut data = List<u8>.with_capacity(args.len() + 20)",
      "        for byte in self.token[0..20].iter() { data.push(byte) }",
      "        for byte in args.as_str().as_bytes().iter() { data.push(byte) }",
      "        let pending = request_bytes(" + ctLiteral(prefix + ".call." + m.name) + ", data.as_slice())?",
      "        Result.Ok(NpmPending { pending })", "    }", "");
  }
  out.push("    /// Transfer the live capability into storage which has no destructor.",
    "    fn detach(&mut self): Result<" + handle + "> {",
    "        if !self.valid { return Result.Err(JsError.InvalidObject) }",
    "        self.valid = false",
    "        Result.Ok(" + handle + " { token: self.token })", "    }", "",
    "    /// Release the opaque handle. In-flight JS work may already have side effects.",
    "    fn dispose(&mut self): Result<()> {",
    "        if !self.valid { return Result.Ok(()) }",
    "        let mut pending = request_bytes(" + ctLiteral(prefix + ".release") + ", self.token[0..20])?",
    "        if pending.poll_bytes()?.is_none() { return Result.Err(JsError.Protocol) }",
    "        self.valid = false",
    "        Result.Ok(())", "    }", "}", "",
    name + " : Drop {",
    "    fn drop(&mut self) { if self.valid { let _ = self.dispose() } }", "}", "");
}

export function carrotBindings(bindings, {alias, browser, adapter, node, entryPath, expressFacade = false, bundlePrefix = null, entryKey = null}) {
  const out = ["//! Generated from locked npm declarations. Do not edit."];
  for (const note of bindings.notes) out.push("// " + note.replace(/[\r\n]/g, " "));
  if (bundlePrefix) out.push("use std.path.executable_resource");
  if (entryPath) out.push("", "/// Entry path in the cache (or an executable-relative resource key on --bundle-foreign).",
    "/// Use a Node/Bun host adapter for APIs needing objects, callbacks or persistent state.",
    `fn npm_entry_path(): str { ${ctLiteral(bundlePrefix ? bundlePrefix + entryKey : entryPath)} }`,
    "/// Absolute path of this application's verified JS entry. Use this with custom native bridges.",
    bundlePrefix ? "fn npm_runtime_entry_path(): Result<String> { Result.Ok(executable_resource(npm_entry_path())?.as_str().to_string()) }" :
      "fn npm_runtime_entry_path(): Result<String> { Result.Ok(npm_entry_path().to_string()) }", "");
  if (expressFacade) out.push(
    "use javascript.express as js_express",
    ...["Application","ExpressError","Method","NameValue","Request","Response","Server"].map(t =>
      "type " + t + " = js_express." + t),
    "",
    "/// Create a native Express 5 app using this locked package. Carrot owns callbacks and the listener lifecycle.",
    `fn application(): Result<Application, ExpressError> { application_with(${ctLiteral(node)}) }`,
    "/// Run the same verified Express package with an explicit absolute Node or Bun executable.",
    "fn application_with(executable: str): Result<Application, ExpressError> {",
    "    let entry = match npm_runtime_entry_path() {",
    "        Result.Ok(entry) => entry,",
    "        Result.Err(_) => return Result.Err(ExpressError.Asset { path: npm_entry_path().to_string() }),",
    "    }",
    "    Application.new(executable, entry.as_str())",
    "}",
    ""
  );
  const classes = browser ? bindings.classes ?? [] : [];
  if (!bindings.records.length && !bindings.items.length && !bindings.types?.size && !classes.length) return out.join("\n") + "\n";
  if (bindings.items.length || classes.length) {
    if (browser) {
      out.push("use browser.{Pending, Ticket, request_text}", "use json");
      if (classes.length) out.push("use browser.{JsError, request_bytes}");
    } else out.push("use javascript.{Arguments, Module}",
      "/// Open the same checked npm adapter for explicit bounded Module.call_many batches.",
      bundlePrefix ?
        `fn npm_module(): Result<Module> { let path = executable_resource(${ctLiteral(bundlePrefix+"adapter.mjs")})?; Result.Ok(Module.new(${ctLiteral(node)}, path.as_str())?) }` :
        `fn npm_module(): Result<Module> { Result.Ok(Module.new(${ctLiteral(node)}, ${ctLiteral(adapter)})?) }`);
  }
  out.push("");
  for (const r of bindings.records) {
    for (const line of r.docs.split("\n").filter(Boolean)) out.push("/// " + line.replaceAll("`", "'"));
    out.push(`struct ${declarationName(r.name)} : Serialize, Deserialize {`);
    for (const field of r.fields) {
      for (const line of field.docs.split("\n").filter(Boolean)) out.push("    /// " + line.replaceAll("`", "'"));
      out.push(`    ${field.name}: ${ctType(field.type)},`);
    }
    out.push("}", "");
  }
  const declared = new Set(bindings.records.map(r => declarationName(r.name)));
  for (const [published,type] of bindings.types ?? []) {
    const name = declarationName(published);
    if (!name || published === "default" || declared.has(name) ||
        bindings.items.some(item => item.name === name) || ["NpmPending","npm_entry_path","npm_module","npm_runtime_entry_path"].includes(name)) continue;
    if (type.kind === "void" || type.kind === "promise") continue;
    const label = ctType(type);
    if (label !== name) out.push("type " + name + " = " + label, "");
  }
  if (browser && (bindings.items.length || classes.length)) {
    out.push(
      "struct NpmPending<T: Deserialize> {",
      "    priv pending: Pending,",
      "}",
      "",
      "NpmPending<T> {",
      "    fn ticket_id(&self): i32 {",
      "        self.pending.id()",
      "    }",
      "",
      "    fn detach(&mut self): Ticket {",
      "        self.pending.detach()",
      "    }",
      "",
      "    fn poll(&mut self): Result<Option<T>> {",
      "        if let Option.Some(text) = self.pending.poll_text()? {",
      "            return Result.Ok(Option.Some(json.from_str<T>(text.as_str())?))",
      "        }",
      "        Result.Ok(Option.None)",
      "    }",
      "}",
      "",
      "fn poll_npm_ticket<T: Deserialize>(ticket: Ticket): Result<Option<T>> {",
      "    if let Option.Some(text) = ticket.poll_text()? {",
      "        return Result.Ok(Option.Some(json.from_str<T>(text.as_str())?))",
      "    }",
      "    Result.Ok(Option.None)",
      "}",
      ""
    );
  }
  for (const i of bindings.items) {
    for (const l of i.docs.split("\n").filter(Boolean)) out.push("/// " + l.replaceAll("`", "'"));
    out.push(`/// npm declaration: ${i.origin.file}:${i.origin.line}.`);
    const args = i.args.map(a => `${declarationName(a.name)}: ${ctType(a.type)}${a.optional ? " = Option.None" : ""}`);
    const result = ctType(i.result);
    out.push(`fn ${i.name}(${args.join(", ")}): Result<${browser ? `NpmPending<${result}>` : result}> {`);
    if (browser) {
      if (i.args.length === 0) {
        out.push(`    let pending = request_text(${ctLiteral("npm." + alias + "." + i.name)}, "[]")?`);
      } else {
        out.push('    let mut args = "[".to_string()');
        for (const [j, a] of i.args.entries()) {
          if (j) out.push('    args.push_str(",")');
          out.push(`    args.push_str(json.to_string(&${declarationName(a.name)})?.as_str())`);
        }
        out.push('    args.push_str("]")',
          `    let pending = request_text(${ctLiteral("npm." + alias + "." + i.name)}, args.as_str())?`);
      }
      out.push("    Result.Ok(NpmPending { pending })");
    } else {
      out.push("    let mut args = Arguments.new()");
      for (const a of i.args) out.push(`    args.push(&${declarationName(a.name)})?`);
      out.push(`    npm_module()?.call<${result}>(${ctLiteral(i.name)}, &args)`);
    }
    out.push("}", "");
  }
  for (const cls of classes) browserClass(out,alias,cls);
  return out.join("\n");
}
