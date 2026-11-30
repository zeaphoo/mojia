/// A record of a committed text or action.
#[derive(Debug, Clone)]
pub struct CommitRecord {
    pub r#type: String,
    pub text: String,
}

impl CommitRecord {
    pub fn new(r#type: &str, text: &str) -> Self {
        CommitRecord {
            r#type: r#type.to_string(),
            text: text.to_string(),
        }
    }
}

/// History of committed text entries.
#[derive(Debug, Clone)]
pub struct CommitHistory {
    records: Vec<CommitRecord>,
}

impl CommitHistory {
    pub fn new() -> Self {
        CommitHistory {
            records: Vec::new(),
        }
    }

    pub fn push(&mut self, record: CommitRecord) {
        self.records.push(record);
    }

    pub fn pop(&mut self) -> Option<CommitRecord> {
        self.records.pop()
    }

    pub fn clear(&mut self) {
        self.records.clear();
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &CommitRecord> {
        self.records.iter()
    }

    pub fn last(&self) -> Option<&CommitRecord> {
        self.records.last()
    }
}

impl Default for CommitHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoIterator for CommitHistory {
    type Item = CommitRecord;
    type IntoIter = std::vec::IntoIter<CommitRecord>;

    fn into_iter(self) -> Self::IntoIter {
        self.records.into_iter()
    }
}
