//! Minimal byte edits for supported project manifests.

use crate::{Error, Format};
use arlott_application::monorepo::ProjectSpec;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};
use toml_edit::{Document, Item, TableLike, Value as TomlValue};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Change {
    /// `version` for the project version, or the dependency location from `read`.
    pub location: String,
    pub previous: String,
    pub replacement: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Patch {
    pub bytes: Vec<u8>,
    pub changes: Vec<Change>,
}

struct Replacement {
    range: Range<usize>,
    value: String,
    change: Change,
}

/// Apply reviewed replacements at exactly one location each and verify the reread manifest.
pub fn apply(spec: &ProjectSpec, bytes: &[u8], changes: &[Change]) -> Result<Patch, Error> {
    if bytes.len() > 1024 * 1024 {
        return Err(Error::Invalid);
    }
    if changes.is_empty()
        || changes.iter().any(|change| {
            change.location.is_empty() || change.replacement.contains(['\n', '\r', '\0'])
        })
    {
        return Err(Error::Edit);
    }
    let mut seen = BTreeSet::new();
    if changes
        .iter()
        .any(|change| !seen.insert(change.location.as_str()))
    {
        return Err(Error::Edit);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
    let format = crate::format_of(spec)?;
    let mut spans = match format {
        Format::Node | Format::Json => json_spans(text, spec, changes)?,
        Format::Cargo | Format::Python | Format::Toml => toml_spans(text, format, spec, changes)?,
        Format::Dotnet => dotnet_spans(text, spec, changes)?,
    };
    if spans.len() != changes.len() {
        return Err(Error::Edit);
    }
    spans.sort_by_key(|span| span.range.start);
    for span in &spans {
        if span.range.start > span.range.end || span.range.end > text.len() {
            return Err(Error::Edit);
        }
    }
    for pair in spans.windows(2) {
        if pair[0].range.end > pair[1].range.start {
            return Err(Error::Edit);
        }
    }
    let mut updated = text.to_owned();
    for span in spans.iter().rev() {
        updated.replace_range(span.range.clone(), &span.value);
    }
    let updated_bytes = updated.into_bytes();
    let (_, manifest) = crate::read(spec, &updated_bytes).map_err(|_| Error::Edit)?;
    for span in &spans {
        if span.change.location == "version" {
            if manifest.version.to_string() != span.change.replacement {
                return Err(Error::Edit);
            }
        } else {
            let dependency = manifest
                .dependencies
                .iter()
                .find(|dependency| dependency.location == span.change.location)
                .ok_or(Error::Edit)?;
            if dependency.constraint.as_deref() != Some(span.change.replacement.as_str()) {
                return Err(Error::Edit);
            }
        }
    }
    Ok(Patch {
        bytes: updated_bytes,
        changes: changes.to_vec(),
    })
}

fn encode_json(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            character if character.is_control() => {
                output.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => output.push(character),
        }
    }
    output
}

#[derive(Clone)]
struct JsonString {
    range: Range<usize>,
    decoded: String,
}

struct JsonScanner<'a> {
    text: &'a str,
    bytes: &'a [u8],
    position: usize,
    values: BTreeMap<Vec<String>, JsonString>,
}

impl<'a> JsonScanner<'a> {
    fn scan(text: &'a str) -> Result<BTreeMap<Vec<String>, JsonString>, Error> {
        let mut scanner = Self {
            text,
            bytes: text.as_bytes(),
            position: 0,
            values: BTreeMap::new(),
        };
        scanner.skip_whitespace();
        let mut path = Vec::new();
        scanner.value(&mut path)?;
        scanner.skip_whitespace();
        if scanner.position != scanner.bytes.len() {
            return Err(Error::Invalid);
        }
        Ok(scanner.values)
    }

    fn skip_whitespace(&mut self) {
        while let Some(&byte) = self.bytes.get(self.position)
            && matches!(byte, b' ' | b'\n' | b'\r' | b'\t')
        {
            self.position += 1;
        }
    }

    fn value(&mut self, path: &mut Vec<String>) -> Result<(), Error> {
        self.skip_whitespace();
        match self.bytes.get(self.position).copied() {
            Some(b'{') => self.object(path),
            Some(b'[') => self.array(path),
            Some(b'"') => {
                let value = self.string()?;
                self.values.insert(path.clone(), value);
                Ok(())
            }
            Some(b't') => self.literal("true"),
            Some(b'f') => self.literal("false"),
            Some(b'n') => self.literal("null"),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(Error::Invalid),
        }
    }

    fn literal(&mut self, expected: &str) -> Result<(), Error> {
        if self.bytes[self.position..].starts_with(expected.as_bytes()) {
            self.position += expected.len();
            Ok(())
        } else {
            Err(Error::Invalid)
        }
    }

    fn number(&mut self) -> Result<(), Error> {
        let start = self.position;
        if self.bytes.get(self.position) == Some(&b'-') {
            self.position += 1;
        }
        match self.bytes.get(self.position).copied() {
            Some(b'0') => self.position += 1,
            Some(b'1'..=b'9') => {
                while self
                    .bytes
                    .get(self.position)
                    .is_some_and(u8::is_ascii_digit)
                {
                    self.position += 1;
                }
            }
            _ => return Err(Error::Invalid),
        }
        if self.bytes.get(self.position) == Some(&b'.') {
            self.position += 1;
            let digits = self.position;
            while self
                .bytes
                .get(self.position)
                .is_some_and(u8::is_ascii_digit)
            {
                self.position += 1;
            }
            if self.position == digits {
                return Err(Error::Invalid);
            }
        }
        if matches!(self.bytes.get(self.position), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.bytes.get(self.position), Some(b'+' | b'-')) {
                self.position += 1;
            }
            let digits = self.position;
            while self
                .bytes
                .get(self.position)
                .is_some_and(u8::is_ascii_digit)
            {
                self.position += 1;
            }
            if self.position == digits {
                return Err(Error::Invalid);
            }
        }
        if self.position == start {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn hex4(&self, start: usize) -> Result<u32, Error> {
        let slice = self.text.get(start..start + 4).ok_or(Error::Invalid)?;
        u32::from_str_radix(slice, 16).map_err(|_| Error::Invalid)
    }

    fn string(&mut self) -> Result<JsonString, Error> {
        if self.bytes.get(self.position) != Some(&b'"') {
            return Err(Error::Invalid);
        }
        self.position += 1;
        let start = self.position;
        let mut decoded = String::new();
        loop {
            let byte = *self.bytes.get(self.position).ok_or(Error::Invalid)?;
            match byte {
                b'"' => {
                    let range = start..self.position;
                    self.position += 1;
                    return Ok(JsonString { range, decoded });
                }
                b'\\' => {
                    self.position += 1;
                    let escape = *self.bytes.get(self.position).ok_or(Error::Invalid)?;
                    self.position += 1;
                    match escape {
                        b'"' => decoded.push('"'),
                        b'\\' => decoded.push('\\'),
                        b'/' => decoded.push('/'),
                        b'b' => decoded.push('\u{8}'),
                        b'f' => decoded.push('\u{c}'),
                        b'n' => decoded.push('\n'),
                        b'r' => decoded.push('\r'),
                        b't' => decoded.push('\t'),
                        b'u' => {
                            let mut code = self.hex4(self.position)?;
                            self.position += 4;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if self.bytes.get(self.position) != Some(&b'\\')
                                    || self.bytes.get(self.position + 1) != Some(&b'u')
                                {
                                    return Err(Error::Invalid);
                                }
                                let low = self.hex4(self.position + 2)?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(Error::Invalid);
                                }
                                self.position += 6;
                                code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                            }
                            decoded.push(char::from_u32(code).ok_or(Error::Invalid)?);
                        }
                        _ => return Err(Error::Invalid),
                    }
                }
                0..=0x1F => return Err(Error::Invalid),
                _ => {
                    let character = self
                        .text
                        .get(self.position..)
                        .and_then(|rest| rest.chars().next())
                        .ok_or(Error::Invalid)?;
                    decoded.push(character);
                    self.position += character.len_utf8();
                }
            }
        }
    }

    fn object(&mut self, path: &mut Vec<String>) -> Result<(), Error> {
        self.position += 1;
        self.skip_whitespace();
        if self.bytes.get(self.position) == Some(&b'}') {
            self.position += 1;
            return Ok(());
        }
        let mut keys = BTreeSet::new();
        loop {
            self.skip_whitespace();
            let key = self.string()?.decoded;
            if !keys.insert(key.clone()) {
                return Err(Error::Invalid);
            }
            self.skip_whitespace();
            if self.bytes.get(self.position) != Some(&b':') {
                return Err(Error::Invalid);
            }
            self.position += 1;
            path.push(key);
            let value = self.value(path);
            path.pop();
            value?;
            self.skip_whitespace();
            match self.bytes.get(self.position).copied() {
                Some(b',') => self.position += 1,
                Some(b'}') => {
                    self.position += 1;
                    return Ok(());
                }
                _ => return Err(Error::Invalid),
            }
        }
    }

    fn array(&mut self, path: &mut Vec<String>) -> Result<(), Error> {
        self.position += 1;
        self.skip_whitespace();
        if self.bytes.get(self.position) == Some(&b']') {
            self.position += 1;
            return Ok(());
        }
        let mut index = 0usize;
        loop {
            path.push(index.to_string());
            let value = self.value(path);
            path.pop();
            value?;
            index += 1;
            self.skip_whitespace();
            match self.bytes.get(self.position).copied() {
                Some(b',') => self.position += 1,
                Some(b']') => {
                    self.position += 1;
                    return Ok(());
                }
                _ => return Err(Error::Invalid),
            }
        }
    }
}

fn json_pointer(raw: Option<&str>) -> Result<Vec<String>, Error> {
    let raw = raw.unwrap_or("/version");
    let Some(rest) = raw.strip_prefix('/') else {
        return Err(Error::Edit);
    };
    rest.split('/')
        .map(|token| {
            let mut decoded = String::with_capacity(token.len());
            let mut characters = token.chars();
            while let Some(character) = characters.next() {
                if character == '~' {
                    match characters.next() {
                        Some('0') => decoded.push('~'),
                        Some('1') => decoded.push('/'),
                        _ => return Err(Error::Edit),
                    }
                } else {
                    decoded.push(character);
                }
            }
            Ok(decoded)
        })
        .collect()
}

fn json_spans(
    text: &str,
    spec: &ProjectSpec,
    changes: &[Change],
) -> Result<Vec<Replacement>, Error> {
    let values = JsonScanner::scan(text)?;
    let version_path = json_pointer(spec.version_key.as_deref())?;
    let mut dependencies = BTreeMap::new();
    for (path, value) in &values {
        if path.len() == 2
            && matches!(
                path[0].as_str(),
                "dependencies" | "devDependencies" | "peerDependencies" | "optionalDependencies"
            )
        {
            dependencies.insert(format!("{}.{}", path[0], path[1]), value);
        }
    }
    changes
        .iter()
        .map(|change| {
            let value = if change.location == "version" {
                values.get(&version_path)
            } else {
                dependencies.get(&change.location).copied()
            }
            .ok_or(Error::Edit)?;
            if value.decoded != change.previous {
                return Err(Error::Edit);
            }
            Ok(Replacement {
                range: value.range.clone(),
                value: encode_json(&change.replacement),
                change: change.clone(),
            })
        })
        .collect()
}

struct TomlString {
    token: Range<usize>,
    decoded: String,
    quote: char,
}

fn toml_string(value: &TomlValue, text: &str) -> Result<TomlString, Error> {
    let token = value.span().ok_or(Error::Edit)?;
    let decoded = value.as_str().ok_or(Error::Edit)?.to_owned();
    let raw = text.get(token.clone()).ok_or(Error::Edit)?;
    let first = *raw.as_bytes().first().ok_or(Error::Edit)?;
    let quote = match first {
        b'"' => '"',
        b'\'' => '\'',
        _ => return Err(Error::Edit),
    };
    if raw.len() < 2
        || raw.as_bytes().last() != Some(&first)
        || raw.starts_with("\"\"\"")
        || raw.starts_with("'''")
    {
        return Err(Error::Edit);
    }
    Ok(TomlString {
        token,
        decoded,
        quote,
    })
}

fn encode_toml(value: &str, quote: char) -> Result<String, Error> {
    if quote == '\'' {
        if value.contains(['\'', '\n', '\r']) {
            return Err(Error::Edit);
        }
        return Ok(value.to_owned());
    }
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            character if character.is_control() => {
                output.push_str(&format!("\\u{:04X}", character as u32));
            }
            character => output.push(character),
        }
    }
    Ok(output)
}

enum TomlTarget {
    Whole(TomlString),
    Python {
        value: TomlString,
        requirement: Range<usize>,
    },
}

fn item_string(item: &Item, text: &str) -> Result<TomlString, Error> {
    toml_string(item.as_value().ok_or(Error::Edit)?, text)
}

fn dotted_item<'a>(document: &'a Document<&str>, key: &str) -> Option<&'a Item> {
    let mut current = document.as_item();
    for part in key.split('.') {
        current = current.as_table_like()?.get(part)?;
    }
    Some(current)
}

fn cargo_targets(
    table: &dyn TableLike,
    prefix: &str,
    text: &str,
    targets: &mut BTreeMap<String, TomlTarget>,
) -> Result<(), Error> {
    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
        let Some(dependencies) = table.get(section).and_then(Item::as_table_like) else {
            continue;
        };
        for (name, item) in dependencies.iter() {
            let location = format!("{prefix}{section}.{name}");
            if let Some(value) = item.as_value()
                && value.as_str().is_some()
            {
                if let Ok(string) = toml_string(value, text) {
                    targets.insert(location, TomlTarget::Whole(string));
                }
            } else if let Some(dependency) = item.as_table_like() {
                if dependency.get("workspace").and_then(Item::as_bool) == Some(true) {
                    continue;
                }
                if let Some(version) = dependency.get("version")
                    && version
                        .as_value()
                        .is_some_and(|value| value.as_str().is_some())
                    && let Ok(string) = item_string(version, text)
                {
                    targets.insert(location, TomlTarget::Whole(string));
                }
            }
        }
    }
    Ok(())
}

fn python_requirement_range(raw: &str) -> Result<Range<usize>, Error> {
    let leading = raw.len() - raw.trim_start().len();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Invalid);
    }
    let boundary = trimmed
        .find(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '-' | '_' | '.'))
        .unwrap_or(trimmed.len());
    if boundary == 0 {
        return Err(Error::Invalid);
    }
    let mut offset = boundary;
    let mut rest = &trimmed[boundary..];
    let whitespace = rest.len() - rest.trim_start().len();
    rest = rest.trim_start();
    offset += whitespace;
    if let Some(extras) = rest.strip_prefix('[') {
        let close = extras.find(']').ok_or(Error::Invalid)?;
        let consumed = 1 + close + 1;
        offset += consumed;
        rest = &rest[consumed..];
        let whitespace = rest.len() - rest.trim_start().len();
        rest = rest.trim_start();
        offset += whitespace;
    }
    let requirement = rest.trim();
    if requirement.is_empty() || requirement.starts_with('@') || requirement.contains(';') {
        return Err(Error::Edit);
    }
    let start = leading + offset;
    Ok(start..start + requirement.len())
}

fn python_targets(
    document: &Document<&str>,
    spec: &ProjectSpec,
    text: &str,
    targets: &mut BTreeMap<String, TomlTarget>,
) -> Result<(), Error> {
    if let Some(version) = dotted_item(
        document,
        spec.version_key.as_deref().unwrap_or("project.version"),
    )
    .and_then(|item| item_string(item, text).ok())
    {
        targets.insert("version".into(), TomlTarget::Whole(version));
    }

    let project = document
        .as_table()
        .get("project")
        .and_then(Item::as_table_like)
        .ok_or(Error::Edit)?;
    if let Some(dependencies) = project.get("dependencies").and_then(Item::as_array) {
        for (index, value) in dependencies.iter().enumerate() {
            if let Ok(value) = toml_string(value, text)
                && let Ok(requirement) = python_requirement_range(&value.decoded)
            {
                targets.insert(
                    format!("project.dependencies.{index}"),
                    TomlTarget::Python { value, requirement },
                );
            }
        }
    }
    if let Some(optional) = project
        .get("optional-dependencies")
        .and_then(Item::as_table_like)
    {
        for (group, item) in optional.iter() {
            let Some(dependencies) = item.as_array() else {
                continue;
            };
            for (index, value) in dependencies.iter().enumerate() {
                if let Ok(value) = toml_string(value, text)
                    && let Ok(requirement) = python_requirement_range(&value.decoded)
                {
                    targets.insert(
                        format!("project.optional-dependencies.{group}.{index}"),
                        TomlTarget::Python { value, requirement },
                    );
                }
            }
        }
    }
    Ok(())
}

fn toml_spans(
    text: &str,
    format: Format,
    spec: &ProjectSpec,
    changes: &[Change],
) -> Result<Vec<Replacement>, Error> {
    let document = Document::parse(text).map_err(|_| Error::Invalid)?;
    let mut targets = BTreeMap::new();
    match format {
        Format::Cargo | Format::Toml => {
            if let Some(version) = dotted_item(
                &document,
                spec.version_key.as_deref().unwrap_or("package.version"),
            )
            .and_then(|item| item_string(item, text).ok())
            {
                targets.insert("version".into(), TomlTarget::Whole(version));
            }
            let root = document.as_table();
            cargo_targets(root, "", text, &mut targets)?;
            if let Some(targets_section) = root.get("target").and_then(Item::as_table_like) {
                for (target, settings) in targets_section.iter() {
                    if let Some(table) = settings.as_table_like() {
                        cargo_targets(table, &format!("target.{target}."), text, &mut targets)?;
                    }
                }
            }
        }
        Format::Python => python_targets(&document, spec, text, &mut targets)?,
        _ => return Err(Error::Format),
    }
    changes
        .iter()
        .map(|change| {
            let target = targets.get(&change.location).ok_or(Error::Edit)?;
            match target {
                TomlTarget::Whole(value) => {
                    if value.decoded != change.previous {
                        return Err(Error::Edit);
                    }
                    Ok(Replacement {
                        range: value.token.start + 1..value.token.end - 1,
                        value: encode_toml(&change.replacement, value.quote)?,
                        change: change.clone(),
                    })
                }
                TomlTarget::Python { value, requirement } => {
                    if value.decoded.get(requirement.clone()) != Some(change.previous.as_str()) {
                        return Err(Error::Edit);
                    }
                    let inner = text
                        .get(value.token.start + 1..value.token.end - 1)
                        .ok_or(Error::Edit)?;
                    if inner != value.decoded {
                        return Err(Error::Edit);
                    }
                    Ok(Replacement {
                        range: value.token.start + 1 + requirement.start
                            ..value.token.start + 1 + requirement.end,
                        value: encode_toml(&change.replacement, value.quote)?,
                        change: change.clone(),
                    })
                }
            }
        })
        .collect()
}

fn xml_escape(value: &str, attribute: bool) -> String {
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' if attribute => output.push_str("&quot;"),
            '\'' if attribute => output.push_str("&apos;"),
            character => output.push(character),
        }
    }
    output
}

fn xml_text_range(
    text: &str,
    node: roxmltree::Node<'_, '_>,
) -> Result<(Range<usize>, String), Error> {
    let mut children = node.children().filter(|child| child.is_text());
    let child = children.next().ok_or(Error::Edit)?;
    if children.next().is_some() {
        return Err(Error::Edit);
    }
    let range = child.range();
    let raw = text.get(range.clone()).ok_or(Error::Edit)?;
    let decoded = child.text().ok_or(Error::Edit)?;
    if raw.trim() != decoded.trim() {
        return Err(Error::Edit);
    }
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        return Err(Error::Edit);
    }
    let leading = raw.len() - raw.trim_start().len();
    let start = range.start + leading;
    Ok((start..start + trimmed.len(), trimmed.to_owned()))
}

fn dotnet_spans(
    text: &str,
    spec: &ProjectSpec,
    changes: &[Change],
) -> Result<Vec<Replacement>, Error> {
    let parsed = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            nodes_limit: 16_384,
            ..roxmltree::ParsingOptions::default()
        },
    )
    .map_err(|_| Error::Invalid)?;
    let project = parsed.root_element();
    if project.tag_name().name() != "Project" {
        return Err(Error::Format);
    }
    let selector = spec.version_key.as_deref().unwrap_or("Version");
    let version = {
        let mut versions = project
            .children()
            .filter(|node| node.has_tag_name("PropertyGroup"))
            .flat_map(|group| group.children())
            .filter(|node| node.has_tag_name(selector));
        match versions.next() {
            Some(node)
                if versions.next().is_none()
                    && !node
                        .ancestors()
                        .any(|ancestor| ancestor.attribute("Condition").is_some()) =>
            {
                xml_text_range(text, node)
                    .ok()
                    .filter(|(_, value)| value.trim_start_matches('v') == value)
            }
            _ => None,
        }
    };
    changes
        .iter()
        .map(|change| {
            if change.location == "version" {
                let (version_range, version_value) = version.clone().ok_or(Error::Edit)?;
                if change.previous != version_value {
                    return Err(Error::Edit);
                }
                return Ok(Replacement {
                    range: version_range,
                    value: xml_escape(&change.replacement, false),
                    change: change.clone(),
                });
            }
            let mut matched = None;
            for (index, node) in project
                .descendants()
                .filter(|node| node.has_tag_name("PackageReference"))
                .enumerate()
            {
                if format!("PackageReference[{index}]") != change.location {
                    continue;
                }
                if matched.replace(node).is_some() {
                    return Err(Error::Edit);
                }
            }
            let node = matched.ok_or(Error::Edit)?;
            let attribute = node
                .attributes()
                .find(|attribute| attribute.name() == "Version");
            let mut children = node
                .children()
                .filter(|child| child.has_tag_name("Version"));
            let child = children.next();
            if attribute.is_some() && child.is_some() || children.next().is_some() {
                return Err(Error::Edit);
            }
            if let Some(attribute) = attribute {
                let range = attribute.range_value();
                let decoded = attribute.value();
                if decoded != change.previous {
                    return Err(Error::Edit);
                }
                if text.get(range.clone()) != Some(decoded) {
                    return Err(Error::Edit);
                }
                return Ok(Replacement {
                    range,
                    value: xml_escape(&change.replacement, true),
                    change: change.clone(),
                });
            }
            let child = child.ok_or(Error::Edit)?;
            let (range, decoded) = xml_text_range(text, child)?;
            if decoded != change.previous {
                return Err(Error::Edit);
            }
            Ok(Replacement {
                range,
                value: xml_escape(&change.replacement, false),
                change: change.clone(),
            })
        })
        .collect()
}
