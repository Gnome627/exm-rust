//! Терпимый разбор XML игры.
//!
//! Файлы под `data/` — windows-1251 и писались под tinyxml, который прощает то, на чём строгий
//! парсер падает (повтор атрибута, мусор между тегами). Поэтому свой разбор: он никогда не
//! отказывается от файла, а берёт всё, что смог понять.

use anyhow::{bail, Context, Result};
use std::path::Path;

#[derive(Debug, Default, Clone)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    pub text: String,
}

impl Element {
    /// Атрибут по имени; регистр имени движок не различает.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn attr_f32(&self, name: &str) -> Option<f32> {
        self.attr(name)?.trim().parse().ok()
    }

    /// Атрибут из чисел через пробел: `org="1.0 2.0 3.0"`.
    pub fn attr_floats(&self, name: &str) -> Option<Vec<f32>> {
        let v: Vec<f32> = self
            .attr(name)?
            .split_whitespace()
            .filter_map(|s| s.parse().ok())
            .collect();
        (!v.is_empty()).then_some(v)
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children
            .iter()
            .filter(move |c| c.name.eq_ignore_ascii_case(name))
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name.eq_ignore_ascii_case(name))
    }
}

impl Element {
    /// Новый элемент без атрибутов.
    pub fn new(name: &str) -> Self {
        Element { name: name.to_string(), ..Default::default() }
    }

    /// Поставить атрибут (заменить, если есть; `SetAttribute`).
    pub fn set(&mut self, name: &str, value: impl ToString) -> &mut Self {
        let value = value.to_string();
        match self.attrs.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
            Some(a) => a.1 = value,
            None => self.attrs.push((name.to_string(), value)),
        }
        self
    }

    /// Добавить ребёнка и вернуть его.
    pub fn add(&mut self, child: Element) -> &mut Element {
        self.children.push(child);
        self.children.last_mut().unwrap()
    }

    /// Ребёнок по имени, а нет такого — новый.
    pub fn child_or_add(&mut self, name: &str) -> &mut Element {
        match self.children.iter().position(|c| c.name.eq_ignore_ascii_case(name)) {
            Some(i) => &mut self.children[i],
            None => self.add(Element::new(name)),
        }
    }
}

/// Текст документа так, как его пишет tinyxml оригинала (`XmlFile::Write`): заголовок cp1251, каждый
/// атрибут на своей строке с отступом табами, пустая строка между соседними элементами, пустой —
/// `/>`.
pub fn write(root: &Element) -> String {
    fn esc(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    }
    fn node(e: &Element, depth: usize, out: &mut String) {
        let tab = "	".repeat(depth);
        out.push_str(&format!("{tab}<{}", e.name));
        for (k, v) in &e.attrs {
            out.push_str(&format!("
{tab}	{k}=\"{}\"", esc(v)));
        }
        if e.children.is_empty() && e.text.is_empty() {
            out.push_str(if e.attrs.is_empty() { "/>
" } else { " />
" });
            return;
        }
        out.push_str(">");
        if !e.text.is_empty() && e.children.is_empty() {
            out.push_str(&esc(&e.text));
            out.push_str(&format!("</{}>
", e.name));
            return;
        }
        out.push('\n');
        for (i, c) in e.children.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            node(c, depth + 1, out);
        }
        out.push_str(&format!("{tab}</{}>
", e.name));
    }
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"windows-1251\" standalone=\"yes\" ?>
");
    node(root, 0, &mut out);
    out
}

/// Записать документ в файл в cp1251 (знаки вне cp1251 заменяются `?`).
pub fn save(root: &Element, path: &Path) -> Result<()> {
    let text = write(root);
    let (bytes, _, _) = encoding_rs::WINDOWS_1251.encode(&text);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, bytes).with_context(|| format!("не записать {}", path.display()))
}

/// Прочитать файл игры в строку: cp1251, как его читает оригинал.
pub fn read_text(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("не открыть {}", path.display()))?;
    let (text, _, _) = encoding_rs::WINDOWS_1251.decode(&bytes);
    Ok(text.into_owned())
}

pub fn load(path: &Path) -> Result<Element> {
    crate::perf::file(crate::perf::Disk::Xml, path, || load_now(path))
}

fn load_now(path: &Path) -> Result<Element> {
    parse(&read_text(path)?).with_context(|| format!("разбор {}", path.display()))
}

pub fn parse(text: &str) -> Result<Element> {
    let mut p = Parser { s: text.as_bytes(), pos: 0 };
    let mut roots = Vec::new();
    p.content(&mut roots, &mut String::new(), None);
    match roots.len() {
        0 => bail!("в документе нет ни одного элемента"),
        1 => Ok(roots.pop().unwrap()),
        _ => Ok(Element { name: String::new(), children: roots, ..Default::default() }),
    }
}

struct Parser<'a> {
    s: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn starts(&self, pat: &str) -> bool {
        self.s[self.pos..].starts_with(pat.as_bytes())
    }

    fn skip_past(&mut self, pat: &str) {
        let pat = pat.as_bytes();
        match self.s[self.pos..].windows(pat.len()).position(|w| w == pat) {
            Some(i) => self.pos += i + pat.len(),
            None => self.pos = self.s.len(),
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.s.len() && self.s[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn slice(&self, from: usize, to: usize) -> &str {
        // Границы всегда стоят на ASCII-символах разметки, так что срез корректен.
        std::str::from_utf8(&self.s[from..to]).unwrap_or("")
    }

    fn name(&mut self) -> String {
        let start = self.pos;
        while self.pos < self.s.len() {
            let c = self.s[self.pos];
            if c.is_ascii_whitespace() || matches!(c, b'=' | b'>' | b'/' | b'<') {
                break;
            }
            self.pos += 1;
        }
        self.slice(start, self.pos).to_string()
    }

    /// Содержимое до закрывающего тега `closing` (или до конца файла у корня).
    fn content(&mut self, out: &mut Vec<Element>, text: &mut String, closing: Option<&str>) {
        while self.pos < self.s.len() {
            if self.s[self.pos] != b'<' {
                let start = self.pos;
                while self.pos < self.s.len() && self.s[self.pos] != b'<' {
                    self.pos += 1;
                }
                text.push_str(&unescape(self.slice(start, self.pos)));
                continue;
            }
            if self.starts("<!--") {
                self.skip_past("-->");
            } else if self.starts("<![CDATA[") {
                let start = self.pos + 9;
                self.skip_past("]]>");
                text.push_str(self.slice(start, self.pos.saturating_sub(3).max(start)));
            } else if self.starts("<?") {
                self.skip_past("?>");
            } else if self.starts("<!") {
                self.skip_past(">");
            } else if self.starts("</") {
                self.pos += 2;
                let name = self.name();
                self.skip_past(">");
                // Чужой закрывающий тег tinyxml молча пропускает — делаем так же.
                if closing.is_some_and(|c| c.eq_ignore_ascii_case(&name)) {
                    return;
                }
            } else {
                self.pos += 1;
                out.push(self.element());
            }
        }
    }

    fn element(&mut self) -> Element {
        let mut el = Element { name: self.name(), ..Default::default() };
        loop {
            self.skip_ws();
            if self.pos >= self.s.len() {
                return el;
            }
            match self.s[self.pos] {
                b'/' => {
                    self.skip_past(">");
                    return el;
                }
                b'>' => {
                    self.pos += 1;
                    break;
                }
                _ => {
                    let key = self.name();
                    self.skip_ws();
                    if self.pos < self.s.len() && self.s[self.pos] == b'=' {
                        self.pos += 1;
                        self.skip_ws();
                        let value = self.value();
                        if !key.is_empty() {
                            el.attrs.push((key, value));
                        }
                    } else if key.is_empty() {
                        self.pos += 1; // мусорный символ — шагнуть, чтобы не зациклиться
                    }
                }
            }
        }
        let name = el.name.clone();
        let mut text = String::new();
        self.content(&mut el.children, &mut text, Some(&name));
        el.text = text.trim().to_string();
        el
    }

    fn value(&mut self) -> String {
        if self.pos >= self.s.len() {
            return String::new();
        }
        let quote = self.s[self.pos];
        if quote != b'"' && quote != b'\'' {
            return self.name();
        }
        self.pos += 1;
        let start = self.pos;
        while self.pos < self.s.len() && self.s[self.pos] != quote {
            self.pos += 1;
        }
        let v = unescape(self.slice(start, self.pos));
        self.pos = (self.pos + 1).min(self.s.len());
        v
    }
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|&e| e <= 8) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => ent
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attrs_and_nesting() {
        let root = parse(
            "<?xml version=\"1.0\"?><!-- c --><World LastId=\"7\">\n<Node id='a' org=\"1 2 3\" />\
             <Node id=\"b\"><Node id=\"c\"/></Node>text &amp; more</World>",
        )
        .unwrap();
        assert_eq!(root.name, "World");
        assert_eq!(root.attr("lastid"), Some("7"));
        assert_eq!(root.children.len(), 2);
        assert_eq!(root.children[0].attr_floats("org"), Some(vec![1.0, 2.0, 3.0]));
        assert_eq!(root.children[1].children[0].attr("id"), Some("c"));
        assert_eq!(root.text, "text & more");
    }

    #[test]
    fn spaces_around_equals() {
        let root = parse("<Prototype\n\tName\t\t= \"Dub\"\n ModelFile = \"dub3\"\n/>").unwrap();
        assert_eq!(root.attr("Name"), Some("Dub"));
        assert_eq!(root.attr("ModelFile"), Some("dub3"));
    }
}
