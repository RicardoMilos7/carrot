//! Bounded XML data reader for Maven POMs. No DTDs or external entities.

#[derive(Debug, Default)]
pub(super) struct Node {
    pub name: String,
    text: String,
    children: Vec<Node>,
}

impl Node {
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|node| node.name == name)
    }

    pub fn children<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter(move |node| node.name == name)
    }

    pub fn all(&self) -> impl Iterator<Item = &Node> {
        self.children.iter()
    }

    pub fn text(&self) -> &str {
        self.text.trim()
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.child(name).map(Node::text).filter(|s| !s.is_empty())
    }
}

fn decode(text: &str, out: &mut String) -> Result<(), String> {
    let mut rest = text;
    while let Some((head, tail)) = rest.split_once('&') {
        out.push_str(head);
        let (word, next) = tail.split_once(';').ok_or("unfinished XML entity")?;
        let ch = match word {
            "amp" => '&',
            "apos" => '\'',
            "quot" => '"',
            "lt" => '<',
            "gt" => '>',
            _ => {
                let code = if let Some(hex) = word.strip_prefix("#x") {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    word.strip_prefix('#').and_then(|decimal| decimal.parse().ok())
                };
                code.and_then(char::from_u32)
                    .filter(|value| matches!(value, '\t' | '\r' | '\n') || *value >= ' ')
                    .ok_or("unsupported XML entity")?
            }
        };
        out.push(ch);
        rest = next;
    }
    out.push_str(rest);
    Ok(())
}

pub(super) fn project(bytes: &[u8]) -> Result<Node, String> {
    let xml = std::str::from_utf8(bytes).map_err(|_| "Maven POM must be UTF-8")?;
    let mut input = xml.trim_start_matches('\u{feff}');
    let mut stack = vec![Node::default()];
    let mut nodes = 0;
    while let Some((head, next)) = input.split_once('<') {
        decode(head, &mut stack.last_mut().unwrap().text)?;
        if let Some(comment) = next.strip_prefix("!--") {
            input = comment.split_once("-->").ok_or("unterminated XML comment")?.1;
        } else if let Some(text) = next.strip_prefix("![CDATA[") {
            let (data, rest) = text.split_once("]]>").ok_or("unterminated XML CDATA section")?;
            stack.last_mut().unwrap().text.push_str(data);
            input = rest;
        } else if let Some(pi) = next.strip_prefix('?') {
            input = pi.split_once("?>").ok_or("unterminated XML declaration")?.1;
        } else if next.starts_with('!') {
            return Err("DTD and XML declarations other than comments/CDATA are not allowed in a Maven POM".into());
        } else {
            // Search for a tag boundary without mistaking a quoted '>' for one.
            let mut quoted = None;
            let mut end = None;
            for (i, ch) in next.char_indices() {
                if quoted == Some(ch) {
                    quoted = None;
                } else if quoted.is_none() {
                    if ch == '"' || ch == '\'' {
                        quoted = Some(ch);
                    } else if ch == '>' {
                        end = Some(i);
                        break;
                    } else if ch == '<' {
                        return Err("invalid nested XML tag".into());
                    }
                }
            }
            let end = end.ok_or("unterminated XML tag")?;
            let tag = next[..end].trim();
            input = &next[end + 1..];
            if let Some(close) = tag.strip_prefix('/') {
                if stack.len() == 1 || stack.last().unwrap().name != close.trim() {
                    return Err(format!("unmatched XML closing tag <{tag}>"));
                }
                let node = stack.pop().unwrap();
                stack.last_mut().unwrap().children.push(node);
                continue;
            }
            let empty = tag.ends_with('/');
            let name = tag.trim_end_matches('/').split_ascii_whitespace().next().unwrap_or("");
            if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.')) {
                return Err("unsupported XML element name in Maven POM".into());
            }
            nodes += 1;
            if nodes > 32_768 || stack.len() > 64 {
                return Err("Maven POM exceeds the XML node or nesting limit".into());
            }
            let node = Node { name: name.into(), ..Default::default() };
            if empty {
                stack.last_mut().unwrap().children.push(node);
            } else {
                stack.push(node);
            }
        }
    }
    if stack.len() != 1 || !input.trim().is_empty() {
        return Err("unterminated XML tag or trailing text".into());
    }
    let mut document = stack.pop().unwrap();
    if document.children.len() != 1 || !document.text().is_empty() {
        return Err("expected one Maven <project> element".into());
    }
    let root = document.children.pop().unwrap();
    if root.name != "project" {
        return Err("expected a Maven <project> element".into());
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_pom_xml_accepts_comments_namespace_and_entities_but_never_dtds() {
        let doc = project(
            br#"<?xml version="1.0"?><project xmlns="https://maven.apache.org/POM/4.0.0">
            <!-- harmless --><name>A &amp; B &#x1F331;</name><properties><x.y>v</x.y></properties><none/>
            <description><![CDATA[<description> here]]></description></project>"#,
        )
        .unwrap();
        assert_eq!(doc.get("name"), Some("A & B 🌱"));
        assert_eq!(doc.child("properties").unwrap().get("x.y"), Some("v"));
        assert_eq!(doc.get("description"), Some("<description> here"));
        for bad in [
            "<!DOCTYPE project SYSTEM 'file:///secret'><project/>",
            "<project>&anything;</project>",
            "<project><x></y></project>",
            "<project/><project/>",
        ] {
            assert!(project(bad.as_bytes()).is_err());
        }
        let deep = format!("<project>{}{}{}</project>", "<x>".repeat(80), "value", "</x>".repeat(80));
        assert!(project(deep.as_bytes()).is_err());
    }
}
