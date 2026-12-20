//! Deterministic resolution of stable Python releases and target markers.
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub(super) struct Target {
    pub python: String,
    pub machine: &'static str,
    pub os: &'static str,
    pub tags: Vec<String>,
}

impl Target {
    pub fn new(target: &str, python: &str, supplied_tags: &[String]) -> Result<Self, String> {
        let v = version(python)?;
        if v.len() != 3 || v[0] != 3 || v[1] < 9 || v.iter().map(u32::to_string).collect::<Vec<_>>().join(".") != python
        {
            return Err("pypi python must pin a CPython 3.9+ release as major.minor.patch".into());
        }
        let (machine, arch) = match target.split('-').next() {
            Some("x86_64") => ("x86_64", "amd64"),
            Some("aarch64") => ("aarch64", "arm64"),
            _ => return Err(format!("unsupported Python wheel target {target}; use x86_64 or aarch64 on desktop")),
        };
        let os = if target.contains("-windows-") {
            "win32"
        } else if target.contains("-apple-darwin") {
            "darwin"
        } else if target.contains("-linux-") {
            "linux"
        } else {
            return Err(format!("unsupported Python wheel target {target}; Python requires a desktop OS"));
        };
        let cp = format!("cp{}{}", v[0], v[1]);
        let mut tags = supplied_tags.to_owned();
        if supplied_tags.is_empty() {
            // Without a libc/deployment pin, do not assume manylinux/musllinux or macOS version.
            if os == "win32" {
                tags.push(format!("{cp}-{cp}-win_{arch}"));
                tags.extend((9..=v[1]).rev().map(|n| format!("cp3{n}-abi3-win_{arch}")));
                tags.push(format!("py3-none-win_{arch}"));
            }
            tags.push(format!("py{}{}-none-any", v[0], v[1]));
            tags.push(format!("{cp}-none-any"));
            tags.push("py3-none-any".into());
        }
        let tags_ok = tags.iter().all(|tag| {
            let Some((py, rest)) = tag.split_once('-') else { return false };
            let Some((abi, platform)) = rest.split_once('-') else { return false };
            if tag.len() > 128 || !tag.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
                return false;
            }
            let correct_py = py == cp
                || py == "py3"
                || py == format!("py3{}", v[1])
                || (abi == "abi3"
                    && py
                        .strip_prefix("cp3")
                        .and_then(|n| n.parse::<u32>().ok())
                        .is_some_and(|n| (9..=v[1]).contains(&n)));
            let correct_abi = abi == "none" || (abi == cp && py == cp) || (abi == "abi3" && py.starts_with("cp3"));
            let correct_platform = if platform == "any" {
                abi == "none"
            } else {
                match os {
                    "win32" => platform == format!("win_{arch}"),
                    "linux" => {
                        (platform.starts_with("manylinux")
                            || platform.starts_with("musllinux")
                            || platform.starts_with("linux_"))
                            && platform.ends_with(&format!("_{machine}"))
                    }
                    "darwin" => {
                        platform.starts_with("macosx_")
                            && (platform.ends_with(&format!("_{}", if machine == "x86_64" { machine } else { arch }))
                                || platform.ends_with("_universal2"))
                    }
                    _ => false,
                }
            };
            correct_py && correct_abi && correct_platform
        });
        if tags.len() > 128 || !tags_ok {
            return Err(format!("invalid Python wheel_tags for CPython {python} on {target}"));
        }
        Ok(Self {
            python: python.into(),
            machine: match (os, machine) {
                ("win32", "x86_64") => "AMD64",
                ("win32", _) => "ARM64",
                ("darwin", "aarch64") => "arm64",
                _ => machine,
            },
            os,
            tags,
        })
    }

    pub fn wheel(&self, name: &str, filename: &str) -> Option<(Vec<u32>, usize)> {
        let fields = filename.strip_suffix(".whl")?.split('-').collect::<Vec<_>>();
        let [project, tag_version, ..] = fields.as_slice() else { return None };
        if !(fields.len() == 5 || fields.len() == 6) || normalize(project).ok()? != name {
            return None;
        }
        let version = version(tag_version).ok()?;
        let (python, abi, platform) = (fields[fields.len() - 3], fields[fields.len() - 2], fields[fields.len() - 1]);
        let tag = self.tags.iter().position(|tag| {
            let (py, rest) = tag.split_once('-').unwrap();
            let (ab, pl) = rest.split_once('-').unwrap();
            python.split('.').any(|p| p == py)
                && abi.split('.').any(|a| a == ab)
                && platform.split('.').any(|p| p == pl)
        })?;
        Some((version, tag))
    }
}

pub(super) fn version(text: &str) -> Result<Vec<u32>, String> {
    if text.is_empty() || text.len() > 64 {
        return Err(format!("unsupported Python release version {text:?}"));
    }
    let release = text
        .split('.')
        .map(|x| {
            if x.is_empty() || !x.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("unsupported Python release version {text:?}; use a stable numeric release"));
            }
            x.parse().map_err(|_| format!("Python release component is too large: {text:?}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(release)
}

pub(super) fn compare(a: &[u32], b: &[u32]) -> std::cmp::Ordering {
    (0..a.len().max(b.len()))
        .map(|i| a.get(i).unwrap_or(&0).cmp(b.get(i).unwrap_or(&0)))
        .find(|o| !o.is_eq())
        .unwrap_or(std::cmp::Ordering::Equal)
}

pub(super) fn normalize(source: &str) -> Result<String, String> {
    let source = source.trim();
    if source.is_empty()
        || source.len() > 128
        || !source.as_bytes()[0].is_ascii_alphanumeric()
        || !source.as_bytes().last().unwrap().is_ascii_alphanumeric()
    {
        return Err(format!("invalid Python distribution or extra name {source:?}"));
    }
    let mut name = String::new();
    for b in source.bytes() {
        if b.is_ascii_alphanumeric() {
            name.push(char::from(b.to_ascii_lowercase()));
        } else if matches!(b, b'.' | b'_' | b'-') {
            if !name.ends_with('-') {
                name.push('-');
            }
        } else {
            return Err(format!("invalid Python distribution or extra name {source:?}"));
        }
    }
    Ok(name)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Constraint {
    op: String,
    release: Vec<u32>,
    wildcard: bool,
}

impl Constraint {
    pub fn parse_all(text: &str) -> Result<Vec<Self>, String> {
        let mut text = text.trim();
        if let Some((inner, "")) = text.strip_prefix('(').and_then(|s| s.rsplit_once(')')) {
            text = inner.trim();
        }
        if text.is_empty() || text == "*" {
            return Ok(Vec::new());
        }
        if text.len() > 256 {
            return Err("Python version constraint is too long".into());
        }
        text.split(',')
            .map(|entry| {
                let entry = entry.trim();
                let operator =
                    ["==", "!=", "<=", ">=", "~=", "<", ">"].into_iter().find(|op| entry.starts_with(op)).unwrap_or("");
                let op = if operator.is_empty() { "==" } else { operator };
                let value = entry[operator.len()..].trim();
                let wildcard = value.ends_with(".*");
                let release = version(value.strip_suffix(".*").unwrap_or(value))?;
                if (wildcard && op != "==" && op != "!=") || (op == "~=" && release.len() < 2) {
                    return Err(format!("unsupported Python version constraint {entry:?}"));
                }
                Ok(Self { op: op.into(), release, wildcard })
            })
            .collect()
    }

    pub fn matches(&self, actual: &[u32]) -> bool {
        if self.wildcard {
            let matched = self.release.iter().enumerate().all(|(i, v)| actual.get(i).unwrap_or(&0) == v);
            return matched == (self.op == "==");
        }
        let order = compare(actual, &self.release);
        match self.op.as_str() {
            "==" => order.is_eq(),
            "!=" => !order.is_eq(),
            "<" => order.is_lt(),
            "<=" => order.is_le(),
            ">" => order.is_gt(),
            ">=" => order.is_ge(),
            "~=" => order.is_ge() && actual.starts_with(&self.release[..self.release.len() - 1]),
            _ => unreachable!(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Requirement {
    pub name: String,
    pub extras: BTreeSet<String>,
    pub needs: Vec<Constraint>,
}

pub(super) fn requirement(
    source: &str,
    target: &Target,
    active_extras: &BTreeSet<String>,
) -> Result<Option<Requirement>, String> {
    if source.len() > 4096 {
        return Err("Python dependency requirement is too long".into());
    }
    let (main, marker) = source.split_once(';').unwrap_or((source, ""));
    if !marker.is_empty() {
        let accepts = marker_eval(marker, target, "")?;
        let mut accept_extra = false;
        for extra in active_extras {
            accept_extra |= marker_eval(marker, target, extra)?;
        }
        if !accepts && !accept_extra {
            return Ok(None);
        }
    }
    let main = main.trim();
    let end = main.find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '.' | '-' | '_')).unwrap_or(main.len());
    let name = normalize(&main[..end])?;
    let tail = main[end..].trim_start();
    let (extras, tail) = if let Some(rest) = tail.strip_prefix('[') {
        let (extras, tail) = rest.split_once(']').ok_or_else(|| format!("unclosed extras in {source:?}"))?;
        (extras.split(',').map(normalize).collect::<Result<BTreeSet<_>, _>>()?, tail)
    } else {
        (BTreeSet::new(), tail)
    };
    if tail.trim_start().starts_with('@') {
        return Err(format!("Python direct URL requirements are not supported: {source:?}"));
    }
    Ok(Some(Requirement { name, extras, needs: Constraint::parse_all(tail)? }))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Token<'a> {
    Word(&'a str),
    Value(&'a str),
    Compare(&'a str),
    Left,
    Right,
}

fn lex(mut s: &str) -> Result<Vec<Token<'_>>, String> {
    let mut tokens = Vec::new();
    loop {
        s = s.trim_start();
        let Some(ch) = s.as_bytes().first() else { break };
        let token = match ch {
            b'(' | b')' => {
                let t = if *ch == b'(' { Token::Left } else { Token::Right };
                s = &s[1..];
                t
            }
            b'"' | b'\'' => {
                let idx = s.as_bytes()[1..].iter().position(|b| b == ch).ok_or("unclosed Python marker quote")? + 1;
                let val = &s[1..idx];
                if val.contains('\\') {
                    return Err("escaping in Python markers is unsupported".into());
                }
                s = &s[idx + 1..];
                Token::Value(val)
            }
            b'<' | b'>' | b'=' | b'!' | b'~' => {
                let idx = if s.as_bytes().get(1) == Some(&b'=') { 2 } else { 1 };
                let t = Token::Compare(&s[..idx]);
                s = &s[idx..];
                t
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let idx = s.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(s.len());
                let t = Token::Word(&s[..idx]);
                s = &s[idx..];
                t
            }
            _ => return Err(format!("invalid Python marker near {s:?}")),
        };
        tokens.push(token);
        if tokens.len() > 256 {
            return Err("Python marker exceeds 256 tokens".into());
        }
    }
    Ok(tokens)
}

struct Marker<'a, 'b> {
    tokens: &'a [Token<'a>],
    n: usize,
    target: &'b Target,
    extra: &'b str,
}

impl<'a> Marker<'a, '_> {
    fn peek(&self) -> Option<Token<'a>> {
        self.tokens.get(self.n).copied()
    }
    fn take(&mut self) -> Option<Token<'a>> {
        let r = self.tokens.get(self.n).copied();
        self.n += 1;
        r
    }
    fn expr(&mut self, depth: u8) -> Result<bool, String> {
        if depth > 16 {
            return Err("Python marker parentheses exceed depth 16".into());
        }
        let mut result = self.term(depth)?;
        while self.peek() == Some(Token::Word("or")) {
            self.take();
            result |= self.term(depth)?;
        }
        Ok(result)
    }
    fn term(&mut self, depth: u8) -> Result<bool, String> {
        let mut result = self.atom(depth)?;
        while self.peek() == Some(Token::Word("and")) {
            self.take();
            result &= self.atom(depth)?;
        }
        Ok(result)
    }
    fn atom(&mut self, depth: u8) -> Result<bool, String> {
        if self.peek() == Some(Token::Left) {
            self.take();
            let r = self.expr(depth + 1)?;
            if self.take() != Some(Token::Right) {
                return Err("unclosed Python marker group".into());
            }
            return Ok(r);
        }
        let left = self.value()?;
        let op = match self.take() {
            Some(Token::Compare(op)) => op.to_owned(),
            Some(Token::Word("in")) => "in".into(),
            Some(Token::Word("not")) if self.take() == Some(Token::Word("in")) => "not in".into(),
            _ => return Err("invalid Python marker comparison".into()),
        };
        let right = self.value()?;
        if op == "in" || op == "not in" {
            return Ok(right.0.contains(&left.0) == (op == "in"));
        }
        if left.1 || right.1 {
            let op = if right.1 && !left.1 {
                match op.as_str() {
                    "<" => ">",
                    "<=" => ">=",
                    ">" => "<",
                    ">=" => "<=",
                    "==" => "==",
                    "!=" => "!=",
                    _ => return Err("invalid reversed Python version comparison".into()),
                }
            } else {
                &op
            };
            let (actual, wanted) = if right.1 && !left.1 { (&right.0, &left.0) } else { (&left.0, &right.0) };
            let release = version(actual)?;
            return Ok(Constraint::parse_all(&format!("{op}{wanted}"))?.iter().all(|c| c.matches(&release)));
        }
        let order = left.0.cmp(&right.0);
        match op.as_str() {
            "==" => Ok(order.is_eq()),
            "!=" => Ok(!order.is_eq()),
            "<" => Ok(order.is_lt()),
            "<=" => Ok(order.is_le()),
            ">" => Ok(order.is_gt()),
            ">=" => Ok(order.is_ge()),
            _ => Err("unsupported Python marker comparison".into()),
        }
    }
    fn value(&mut self) -> Result<(String, bool), String> {
        match self.take().ok_or("Python marker operand missing")? {
            Token::Value(t) => Ok((t.into(), false)),
            Token::Word(t) => {
                let t = t.to_owned();
                let (s, is_version) = match t.as_str() {
                    "python_version" => (self.target.python.rsplit_once('.').unwrap().0, true),
                    "python_full_version" | "implementation_version" => (self.target.python.as_str(), true),
                    "implementation_name" => ("cpython", false),
                    "platform_python_implementation" => ("CPython", false),
                    "sys_platform" => (self.target.os, false),
                    "os_name" => (if self.target.os == "win32" { "nt" } else { "posix" }, false),
                    "platform_system" => (
                        match self.target.os {
                            "win32" => "Windows",
                            "darwin" => "Darwin",
                            _ => "Linux",
                        },
                        false,
                    ),
                    "platform_machine" => (self.target.machine, false),
                    "extra" => (self.extra, false),
                    _ => {
                        return Err(format!("unsupported Python marker variable {t:?}; cannot infer the target value"));
                    }
                };
                Ok((s.into(), is_version))
            }
            _ => Err("invalid Python marker operand".into()),
        }
    }
}

fn marker_eval(source: &str, target: &Target, extra: &str) -> Result<bool, String> {
    let tokens = lex(source)?;
    let mut eval = Marker { tokens: &tokens, n: 0, target, extra };
    let value = eval.expr(0)?;
    if eval.n != tokens.len() {
        return Err("trailing tokens in Python marker".into());
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target() -> Target {
        Target::new("x86_64-unknown-linux-gnu", "3.12.16", &[]).unwrap()
    }
    #[test]
    fn stable_constraints_match_bounds_expansion_and_exclusion() {
        let needs = Constraint::parse_all("~=1.2.1, !=1.2.3, >1.2.1").unwrap();
        let matches = |s| needs.iter().all(|c| c.matches(&version(s).unwrap()));
        assert!(matches("1.2.4"));
        assert!(!matches("1.2.3"));
        assert!(!matches("1.3.0"));
        assert!(!matches("1.2.1"));
        assert!(Constraint::parse_all("==1.0.*").unwrap()[0].matches(&[1]));
        assert!(Constraint::parse_all("==1.0").unwrap()[0].matches(&[1, 0, 0]));
        assert!(Constraint::parse_all("1!2.0").is_err());
    }
    #[test]
    fn marker_uses_target_and_optional_extra_and_checks_every_branch() {
        let t = target();
        let extras = BTreeSet::from(["standard".into()]);
        assert!(
            requirement(
                "other_pkg[FoO]>=1; extra == 'standard' and (sys_platform == 'linux' or python_version < '3.10')",
                &t,
                &extras
            )
            .unwrap()
            .is_some_and(|d| d.name == "other-pkg" && d.extras.contains("foo"))
        );
        assert!(
            requirement("uvloop; sys_platform == 'win32' or python_version < '3.11'", &t, &extras).unwrap().is_none()
        );
        assert!(
            requirement("x; '3.10' < python_version and implementation_name in 'cpython;pypy'", &t, &extras)
                .unwrap()
                .is_some()
        );
        assert!(requirement("foo; python_version >= '3' or unknown == 'yes'", &t, &extras).is_err());
        assert!(requirement("foo @ https://example.net/foo", &t, &extras).is_err());
    }
    #[test]
    fn wheel_rank_uses_explicit_abi_platform_and_pure_wheel_fallback() {
        let t = target();
        assert_eq!(t.wheel("quoted-name", "quoted_name-1.0.10-py2.py3-none-any.whl"), Some((vec![1, 0, 10], 2)));
        assert!(t.wheel("quoted-name", "quoted_name-1.0.10-cp312-cp312-manylinux_2_17_x86_64.whl").is_none());
        let explicit = vec!["cp312-cp312-manylinux_2_17_x86_64".into(), "py3-none-any".into()];
        let t = Target::new("x86_64-unknown-linux-gnu", "3.12.16", &explicit).unwrap();
        assert_eq!(
            t.wheel("quoted-name", "quoted_name-1.2-cp312-cp312-manylinux_2_17_x86_64.manylinux2014_x86_64.whl"),
            Some((vec![1, 2], 0))
        );
        assert!(t.wheel("quoted-name", "quoted_name-1.0a2-py3-none-any.whl").is_none());
        assert!(Target::new("aarch64-unknown-linux-gnu", "3.12.16", &explicit).is_err());
        assert!(Target::new("x86_64-unknown-linux-gnu", "3.12", &[]).is_err());
    }
}
