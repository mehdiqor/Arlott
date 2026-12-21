//! The built-in branch checks used before repository policy is loaded.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BranchViolation {
    RefSyntax,
    Naming,
}

impl BranchViolation {
    pub fn rule_id(self) -> &'static str {
        match self {
            Self::RefSyntax => "branch.ref",
            Self::Naming => "branch.name",
        }
    }
}

pub fn check(name: &str) -> Result<(), BranchViolation> {
    if matches!(name, "" | "HEAD")
        || name.starts_with('-')
        || name.ends_with('.')
        || name.contains("..")
        || name.contains("@{")
        || name
            .bytes()
            .any(|ch| ch <= b' ' || ch == 127 || b"~^:?*[\\".contains(&ch))
        || name
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.') || part.ends_with(".lock"))
    {
        return Err(BranchViolation::RefSyntax);
    }

    if name.split('/').any(|part| {
        !part.starts_with(lowercase_or_digit)
            || !part.ends_with(lowercase_or_digit)
            || !part
                .chars()
                .all(|ch| lowercase_or_digit(ch) || matches!(ch, '-' | '.'))
    }) {
        return Err(BranchViolation::Naming);
    }

    Ok(())
}

fn lowercase_or_digit(character: char) -> bool {
    character.is_ascii_lowercase() || character.is_ascii_digit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_refs_before_the_minimal_naming_policy() {
        for name in ["main", "feature/payment-retry", "release/1.2.3", "fix/12"] {
            assert_eq!(check(name), Ok(()), "{name}");
        }
        for name in [
            "",
            "HEAD",
            "-branch",
            "feature//payment",
            "a..b",
            "topic.lock",
            "a@{b",
            "x y",
            ".cache/file",
            "a\\b",
        ] {
            assert_eq!(check(name), Err(BranchViolation::RefSyntax), "{name}");
        }
        for name in [
            "Payment",
            "@",
            "work_space",
            "feature/test-",
            "feature/پرداخت",
        ] {
            assert_eq!(check(name), Err(BranchViolation::Naming), "{name}");
        }
    }
}
