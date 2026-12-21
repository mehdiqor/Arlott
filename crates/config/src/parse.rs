//! Parse documents without expanding tags, aliases or duplicate keys.

use crate::{ConfigError, Location, pointer};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, path::Path, str::Chars};
use yaml_rust2::{
    Yaml,
    parser::{Event, Parser},
    scanner::{Marker, TScalarStyle},
};

const MAX_DEPTH: usize = 32;
const MAX_NODES: usize = 16_384;

pub(crate) struct Document {
    pub value: Value,
    pub locations: BTreeMap<String, Location>,
}

pub(crate) fn parse(source: &Path, text: &str, json: bool) -> Result<Document, ConfigError> {
    if json {
        return JsonReader {
            text,
            offset: 0,
            line_starts: std::iter::once(0)
                .chain(
                    text.bytes()
                        .enumerate()
                        .filter_map(|(index, byte)| (byte == b'\n').then_some(index + 1)),
                )
                .collect(),
            locations: BTreeMap::new(),
            source,
        }
        .parse();
    }
    let mut reader = Reader {
        parser: Parser::new(text.chars()),
        source,
        locations: BTreeMap::new(),
        nodes: 0,
    };
    reader.expect(Event::StreamStart)?;
    reader.expect(Event::DocumentStart)?;
    let (value, _) = reader.value("", 0)?;
    reader.expect(Event::DocumentEnd)?;
    reader.expect(Event::StreamEnd)?;
    Ok(Document {
        value,
        locations: reader.locations,
    })
}

struct Reader<'a> {
    parser: Parser<Chars<'a>>,
    source: &'a Path,
    locations: BTreeMap<String, Location>,
    nodes: usize,
}

impl Reader<'_> {
    fn next(&mut self) -> Result<(Event, Marker), ConfigError> {
        self.parser.next_token().map_err(|error| {
            self.error(
                *error.marker(),
                "",
                "invalid configuration syntax",
                "Correct the syntax at the indicated location.",
            )
        })
    }

    fn expect(&mut self, expected: Event) -> Result<(), ConfigError> {
        let (event, mark) = self.next()?;
        if event != expected {
            return Err(self.error(
                mark,
                "",
                "expected one document",
                "Keep one configuration object per file.",
            ));
        }
        Ok(())
    }

    fn value(&mut self, path: &str, depth: usize) -> Result<(Value, Marker), ConfigError> {
        let (event, mark) = self.next()?;
        let value = self.node(event, mark, path, depth)?;
        Ok((value, mark))
    }

    fn node(
        &mut self,
        event: Event,
        mark: Marker,
        path: &str,
        depth: usize,
    ) -> Result<Value, ConfigError> {
        self.nodes += 1;
        if depth > MAX_DEPTH || self.nodes > MAX_NODES {
            return Err(self.error(
                mark,
                path,
                "document complexity limit exceeded",
                "Reduce configuration nesting or size.",
            ));
        }
        self.locations.insert(path.to_owned(), self.location(mark));
        match event {
            Event::Scalar(text, style, 0, None) => self.scalar(text, style, mark, path),
            Event::MappingStart(0, None) => self.mapping(path, depth),
            Event::SequenceStart(0, None) => self.sequence(path, depth),
            _ => Err(self.error(
                mark,
                path,
                "unsupported YAML node",
                "Use plain values and remove anchors, aliases and tags.",
            )),
        }
    }

    fn scalar(
        &self,
        text: String,
        style: TScalarStyle,
        mark: Marker,
        path: &str,
    ) -> Result<Value, ConfigError> {
        if style != TScalarStyle::Plain {
            return Ok(Value::String(text));
        }
        match Yaml::from_str(&text) {
            Yaml::Null => Ok(Value::Null),
            Yaml::Boolean(value) => Ok(Value::Bool(value)),
            Yaml::Integer(value) => Ok(Value::from(value)),
            Yaml::Real(value) => value
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .ok_or_else(|| {
                    self.error(
                        mark,
                        path,
                        "non-finite number",
                        "Use a finite numeric value or quote the text.",
                    )
                }),
            _ => Ok(Value::String(text)),
        }
    }

    fn mapping(&mut self, path: &str, depth: usize) -> Result<Value, ConfigError> {
        let mut entries = Map::new();
        loop {
            let (event, mark) = self.next()?;
            let key = match event {
                Event::MappingEnd => break,
                Event::Scalar(key, _, 0, None) if key != "<<" && !key.is_empty() => key,
                _ => {
                    return Err(self.error(
                        mark,
                        path,
                        "unsupported object key",
                        "Use nonempty string keys without merge directives.",
                    ));
                }
            };
            let member = pointer(path, &key);
            if entries.contains_key(&key) {
                return Err(self.error(
                    mark,
                    &member,
                    "duplicate key",
                    "Keep one definition for this field.",
                ));
            }
            let (event, _) = self.next()?;
            entries.insert(key, self.node(event, mark, &member, depth + 1)?);
        }
        Ok(Value::Object(entries))
    }

    fn sequence(&mut self, path: &str, depth: usize) -> Result<Value, ConfigError> {
        let mut items = Vec::new();
        loop {
            let (event, mark) = self.next()?;
            if event == Event::SequenceEnd {
                break;
            }
            let member = pointer(path, &items.len().to_string());
            items.push(self.node(event, mark, &member, depth + 1)?);
        }
        Ok(Value::Array(items))
    }

    fn location(&self, mark: Marker) -> Location {
        Location::new(self.source, mark.line(), mark.col() + 1)
    }

    fn error(
        &self,
        mark: Marker,
        path: &str,
        issue: &'static str,
        remedy: &'static str,
    ) -> ConfigError {
        ConfigError::invalid(self.location(mark), path, issue, remedy)
    }
}

struct JsonReader<'a> {
    text: &'a str,
    offset: usize,
    line_starts: Vec<usize>,
    locations: BTreeMap<String, Location>,
    source: &'a Path,
}

impl JsonReader<'_> {
    fn parse(mut self) -> Result<Document, ConfigError> {
        let value = self.node("", 0)?;
        self.whitespace();
        if self.offset != self.text.len() {
            return Err(self.error(
                "",
                "extra JSON input",
                "Keep one configuration object per file.",
            ));
        }
        Ok(Document {
            value,
            locations: self.locations,
        })
    }

    fn node(&mut self, path: &str, depth: usize) -> Result<Value, ConfigError> {
        self.whitespace();
        if depth > MAX_DEPTH || self.locations.len() >= MAX_NODES {
            return Err(self.error(
                path,
                "document complexity limit exceeded",
                "Reduce configuration nesting or size.",
            ));
        }
        self.locations.insert(path.into(), self.location());
        if self.take(b'{') {
            let mut fields = Map::new();
            if !self.take(b'}') {
                loop {
                    let key_location = self.location();
                    let key: String = self.scalar(path)?;
                    let member = pointer(path, &key);
                    if fields.contains_key(&key) {
                        return Err(ConfigError::invalid(
                            key_location,
                            &member,
                            "duplicate key",
                            "Keep one definition for this field.",
                        ));
                    }
                    self.expect(b':', &member)?;
                    fields.insert(key, self.node(&member, depth + 1)?);
                    self.locations.insert(member, key_location);
                    if self.take(b'}') {
                        break;
                    }
                    self.expect(b',', path)?;
                    self.whitespace();
                }
            }
            Ok(Value::Object(fields))
        } else if self.take(b'[') {
            let mut items = Vec::new();
            if !self.take(b']') {
                loop {
                    items.push(self.node(&pointer(path, &items.len().to_string()), depth + 1)?);
                    if self.take(b']') {
                        break;
                    }
                    self.expect(b',', path)?;
                }
            }
            Ok(Value::Array(items))
        } else {
            self.scalar(path)
        }
    }

    fn scalar<T>(&mut self, path: &str) -> Result<T, ConfigError>
    where
        T: serde::de::DeserializeOwned,
    {
        let mut stream =
            serde_json::Deserializer::from_str(&self.text[self.offset..]).into_iter::<T>();
        let value = match stream.next() {
            Some(Ok(value)) => value,
            _ => {
                return Err(self.error(
                    path,
                    "invalid JSON value",
                    "Correct the JSON at the indicated location.",
                ));
            }
        };
        self.offset += stream.byte_offset();
        Ok(value)
    }

    fn expect(&mut self, expected: u8, path: &str) -> Result<(), ConfigError> {
        if self.take(expected) {
            Ok(())
        } else {
            Err(self.error(
                path,
                "invalid JSON syntax",
                "Correct the object or array separators.",
            ))
        }
    }

    fn take(&mut self, expected: u8) -> bool {
        self.whitespace();
        if self.text.as_bytes().get(self.offset) == Some(&expected) {
            self.offset += 1;
            return true;
        }
        false
    }

    fn whitespace(&mut self) {
        self.offset += self.text.as_bytes()[self.offset..]
            .iter()
            .take_while(|byte| matches!(byte, b' ' | b'\n' | b'\r' | b'\t'))
            .count();
    }

    fn location(&self) -> Location {
        let line = self
            .line_starts
            .partition_point(|start| *start <= self.offset);
        let start = self.line_starts[line - 1];
        Location::new(self.source, line, self.offset - start + 1)
    }

    fn error(&self, path: &str, issue: &'static str, remedy: &'static str) -> ConfigError {
        ConfigError::invalid(self.location(), path, issue, remedy)
    }
}
