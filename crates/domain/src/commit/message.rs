use super::Convention;

#[derive(Debug)]
pub struct Message<'a> {
    pub kind: &'a str,
    pub scopes: Vec<&'a str>,
    pub subject: &'a str,
    pub body: Vec<&'a str>,
    pub trailers: Vec<Trailer<'a>>,
    pub breaking_header: bool,
}

impl Message<'_> {
    pub fn breaking_footer(&self) -> bool {
        self.trailers
            .iter()
            .any(|trailer| matches!(trailer.name, "BREAKING CHANGE" | "BREAKING-CHANGE"))
    }

    pub fn breaking(&self) -> bool {
        self.breaking_header || self.breaking_footer()
    }
}

#[derive(Debug)]
pub struct Trailer<'a> {
    pub name: &'a str,
    pub value_lines: Vec<&'a str>,
}

#[derive(Debug)]
pub(super) struct SyntaxError {
    pub rule: &'static str,
    pub remedy: &'static str,
}

const HEADER: SyntaxError = SyntaxError {
    rule: "commit.header",
    remedy: "Use the selected preset's type, optional scope and subject syntax.",
};

pub(super) fn parse(input: &str, convention: Convention) -> Result<Message<'_>, SyntaxError> {
    if input.contains('\0') {
        return Err(SyntaxError {
            rule: "commit.encoding",
            remedy: "Use a text message without NUL bytes.",
        });
    }
    let mut lines = input.lines();
    let Some(header) = lines.next().filter(|header| !header.trim().is_empty()) else {
        return Err(SyntaxError {
            rule: "commit.empty",
            remedy: "Provide a nonempty commit subject.",
        });
    };
    let (kind, scopes, subject, breaking_header) = match convention {
        Convention::Gitmoji => gitmoji(header).ok_or(HEADER)?,
        _ => conventional(header).ok_or(HEADER)?,
    };
    let remaining: Vec<&str> = lines.collect();
    if remaining
        .first()
        .is_some_and(|line| !line.trim().is_empty())
    {
        return Err(SyntaxError {
            rule: "commit.separator",
            remedy: "Insert a blank line between the subject and the following text.",
        });
    }
    let last_nonempty = remaining
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .map_or(0, |index| index + 1);
    let tail = &remaining[..last_nonempty];
    let first_trailer = (1..tail.len())
        .find(|&index| tail[index - 1].trim().is_empty() && trailer(tail[index]).is_some());
    let mut trailers: Vec<Trailer<'_>> = Vec::new();
    let body = first_trailer.map_or(tail, |start| {
        for &line in &tail[start..] {
            if let Some((name, value)) = trailer(line) {
                trailers.push(Trailer {
                    name,
                    value_lines: vec![value],
                });
            } else if let Some(previous) = trailers.last_mut() {
                previous.value_lines.push(line);
            }
        }
        &tail[..start]
    });
    if trailers.iter().any(|trailer| {
        matches!(trailer.name, "BREAKING CHANGE" | "BREAKING-CHANGE")
            && trailer
                .value_lines
                .iter()
                .all(|line| line.trim().is_empty())
    }) {
        return Err(SyntaxError {
            rule: "commit.breaking.description",
            remedy: "Explain the breaking change in the trailer.",
        });
    }
    Ok(Message {
        kind,
        scopes,
        subject,
        body: body.to_vec(),
        trailers,
        breaking_header,
    })
}

type Header<'a> = (&'a str, Vec<&'a str>, &'a str, bool);

fn conventional(header: &str) -> Option<Header<'_>> {
    let (prefix, subject) = header.split_once(": ")?;
    let breaking = prefix.ends_with('!');
    let prefix = prefix.strip_suffix('!').unwrap_or(prefix);
    let (kind, scopes) = if let Some((kind, scope)) = prefix.split_once('(') {
        (kind, scopes(scope.strip_suffix(')')?)?)
    } else {
        (prefix, Vec::new())
    };
    if !kind.starts_with(|character: char| character.is_ascii_alphabetic())
        || !kind
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        || subject.trim().is_empty()
    {
        return None;
    }
    Some((kind, scopes, subject, breaking))
}

fn gitmoji(header: &str) -> Option<Header<'_>> {
    let (kind, rest) = header.split_once(' ')?;
    static EMOJI: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^(?::[a-z0-9_+-]+:|[\p{Extended_Pictographic}\p{Emoji_Presentation}][\p{Extended_Pictographic}\p{Emoji_Presentation}\u{fe0f}\u{200d}]*)$")
            .expect("valid Gitmoji expression")
    });
    if !EMOJI.is_match(kind) {
        return None;
    }
    let (scopes, subject) = if let Some(rest) = rest.strip_prefix('(') {
        let (scope, text) = rest.split_once(')')?;
        let text = text.strip_prefix(':').unwrap_or(text);
        (scopes(scope)?, text.strip_prefix(' ')?)
    } else {
        (Vec::new(), rest)
    };
    (!subject.trim().is_empty()).then_some((kind, scopes, subject, false))
}

fn scopes(raw: &str) -> Option<Vec<&str>> {
    raw.split(',')
        .map(|scope| {
            let scope = scope.trim();
            (!scope.is_empty() && !scope.contains(['(', ')', ':', '\0'])).then_some(scope)
        })
        .collect()
}

fn trailer(line: &str) -> Option<(&str, &str)> {
    if let Some(value) = line.strip_prefix("BREAKING CHANGE: ") {
        return Some(("BREAKING CHANGE", value));
    }
    let (name, value) = line.split_once(": ").or_else(|| {
        line.split_once(" #")
            .map(|(name, _)| (name, &line[name.len() + 1..]))
    })?;
    if name.starts_with(|character: char| character.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Some((name, value));
    }
    None
}
