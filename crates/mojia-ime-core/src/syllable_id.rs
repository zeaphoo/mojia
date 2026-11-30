//! Syllable ID type and Code vector for the pinyin engine.

/// Unique identifier for a pinyin syllable within a dictionary.
pub type SyllableId = i32;

/// A sequence of syllable IDs representing a word's pronunciation.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Code(pub Vec<SyllableId>);

impl Code {
    pub fn new() -> Self {
        Code(Vec::new())
    }

    pub fn from_slice(ids: &[SyllableId]) -> Self {
        Code(ids.to_vec())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn push(&mut self, id: SyllableId) {
        self.0.push(id);
    }

    pub fn extend(&mut self, other: &Code) {
        self.0.extend_from_slice(&other.0);
    }

    pub fn to_vec(&self) -> &[SyllableId] {
        &self.0
    }

    pub fn iter(&self) -> std::slice::Iter<'_, SyllableId> {
        self.0.iter()
    }
}

impl From<Vec<SyllableId>> for Code {
    fn from(v: Vec<SyllableId>) -> Self {
        Code(v)
    }
}

impl std::fmt::Display for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[")?;
        for (i, id) in self.0.iter().enumerate() {
            if i > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{}", id)?;
        }
        write!(f, "]")
    }
}

/// Maximum number of syllables in a code used for the index key.
pub const INDEX_CODE_MAX_LENGTH: usize = 3;
