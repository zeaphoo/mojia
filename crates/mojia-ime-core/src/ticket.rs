use crate::schema::Schema;
use crate::Engine;

/// Ticket: the dependency-injection context passed to every component constructor.
///
/// In librime, Ticket provides access to the engine, schema, and namespace
/// for component configuration lookup.
#[derive(Debug, Clone)]
pub struct Ticket {
    /// The engine this component belongs to (None for null tickets).
    pub engine: Option<*const dyn Engine>,
    /// The schema providing configuration (None for null tickets).
    pub schema: Option<*const Schema>,
    /// Component namespace (used for config lookup).
    pub name_space: String,
    /// Component class name.
    pub klass: String,
}

impl Ticket {
    /// Create a null ticket with no engine/schema references.
    /// Used when constructing components via Registry where engine access
    /// is not needed at creation time.
    pub fn null() -> Self {
        Ticket {
            engine: None,
            schema: None,
            name_space: String::new(),
            klass: String::new(),
        }
    }

    /// Create a null ticket with a specific class name and namespace.
    pub fn null_with_class(klass: &str, name_space: &str) -> Self {
        Ticket {
            engine: None,
            schema: None,
            name_space: name_space.to_string(),
            klass: klass.to_string(),
        }
    }

    pub fn new(engine: &(impl Engine + 'static), schema: &Schema) -> Self {
        Ticket {
            engine: Some(engine as *const dyn Engine),
            schema: Some(schema as *const Schema),
            name_space: String::new(),
            klass: String::new(),
        }
    }

    pub fn new_with_namespace(
        engine: &(impl Engine + 'static),
        schema: &Schema,
        prescription: &str,
    ) -> Self {
        let (klass, name_space) = parse_prescription(prescription);
        Ticket {
            engine: Some(engine as *const dyn Engine),
            schema: Some(schema as *const Schema),
            name_space,
            klass,
        }
    }

    /// Get the engine reference (unsafe, but follows librime's raw pointer pattern).
    /// Panics if this is a null ticket.
    pub unsafe fn engine(&self) -> &dyn Engine {
        &*self.engine.expect("null ticket has no engine")
    }

    /// Get the schema reference.
    /// Panics if this is a null ticket.
    pub unsafe fn schema(&self) -> &Schema {
        &*self.schema.expect("null ticket has no schema")
    }

    /// Try to get the engine reference, returning None for null tickets.
    pub unsafe fn try_engine(&self) -> Option<&dyn Engine> {
        self.engine.map(|p| &*p)
    }

    /// Try to get the schema reference, returning None for null tickets.
    pub unsafe fn try_schema(&self) -> Option<&Schema> {
        self.schema.map(|p| &*p)
    }
}

/// Parse a prescription like "klass@alias" into (klass, namespace).
/// If no @alias, namespace is the same as klass.
fn parse_prescription(prescription: &str) -> (String, String) {
    if let Some(at_pos) = prescription.find('@') {
        let klass = prescription[..at_pos].to_string();
        let name_space = prescription[at_pos + 1..].to_string();
        (
            klass.clone(),
            if name_space.is_empty() {
                klass
            } else {
                name_space
            },
        )
    } else {
        let klass = prescription.to_string();
        (klass.clone(), klass)
    }
}

// SAFETY: Ticket contains raw pointers that mirror C++ shared_ptr semantics.
// Engine and Schema objects are managed by Session and outlive the Ticket.
unsafe impl Send for Ticket {}
unsafe impl Sync for Ticket {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_prescription() {
        let (klass, ns) = parse_prescription("speller");
        assert_eq!(klass, "speller");
        assert_eq!(ns, "speller");

        let (klass, ns) = parse_prescription("translator@english");
        assert_eq!(klass, "translator");
        assert_eq!(ns, "english");
    }

    #[test]
    fn test_null_ticket() {
        let t = Ticket::null();
        assert!(t.engine.is_none());
        assert!(t.schema.is_none());
        assert_eq!(t.klass, "");
        assert_eq!(t.name_space, "");
    }

    #[test]
    fn test_null_with_class() {
        let t = Ticket::null_with_class("speller", "my_speller");
        assert_eq!(t.klass, "speller");
        assert_eq!(t.name_space, "my_speller");
        assert!(t.engine.is_none());
    }
}
