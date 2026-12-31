use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tokenizer {
    #[default]
    Cl100kBase,
    O200kBase,
    /// Deliberately an estimate, never presented as a model-specific count.
    Estimate,
}

impl Tokenizer {
    #[must_use]
    pub fn count(self, text: &str) -> usize {
        match self {
            Self::Cl100kBase => tiktoken_rs::cl100k_base_singleton()
                .encode_ordinary(text)
                .len(),
            Self::O200kBase => tiktoken_rs::o200k_base_singleton()
                .encode_ordinary(text)
                .len(),
            Self::Estimate => text.len().div_ceil(4),
        }
    }
    #[must_use]
    pub fn count_kind(self) -> &'static str {
        match self {
            Self::Estimate => "estimated-bytes-div-4",
            _ => "exact-text-encoding",
        }
    }
}

impl std::str::FromStr for Tokenizer {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "cl100k_base" => Ok(Self::Cl100kBase),
            "o200k_base" => Ok(Self::O200kBase),
            "estimate" => Ok(Self::Estimate),
            _ => Err(format!(
                "unsupported tokenizer {s:?}; use cl100k_base, o200k_base, estimate"
            )),
        }
    }
}
