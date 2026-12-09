//! Versioned law constants. Every constant carries a version and an amendment
//! price, and every amendment is a priced, recorded event: laws change loudly
//! or not at all.

use std::collections::BTreeMap;

/// One law constant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Constant {
    /// Constant name.
    pub name: Box<str>,
    /// Current value.
    pub value: Box<str>,
    /// Version, rising on every amendment.
    pub version: u32,
    /// Price of the next amendment.
    pub price: u64,
}

/// One recorded amendment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Amendment {
    /// Constant name.
    pub name: Box<str>,
    /// Version amended from.
    pub from: u32,
    /// Version amended to.
    pub to: u32,
    /// Price paid.
    pub price: u64,
}

/// Versioned constants with priced amendments.
#[derive(Clone, Debug, Default)]
pub struct ConstantsLedger {
    constants: BTreeMap<Box<str>, Constant>,
    amendments: Vec<Amendment>,
}

impl ConstantsLedger {
    /// Empty ledger.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Declare a constant at version 1; refuses a duplicate name.
    pub fn declare(&mut self, name: &str, value: &str, price: u64) -> bool {
        let key: Box<str> = name.into();
        if self.constants.contains_key(&key) {
            return false;
        }
        self.constants.insert(
            key.clone(),
            Constant {
                name: key,
                value: value.into(),
                version: 1,
                price,
            },
        );
        true
    }

    /// Amend one constant. Returns the recorded event; `None` for an unknown
    /// name or an unchanged value, which is not an amendment.
    pub fn amend(&mut self, name: &str, value: &str, price: u64) -> Option<Amendment> {
        let constant = self.constants.get_mut(name)?;
        if constant.value.as_ref() == value {
            return None;
        }
        let from = constant.version;
        constant.value = value.into();
        constant.version = constant.version.saturating_add(1);
        constant.price = price;
        let amendment = Amendment {
            name: constant.name.clone(),
            from,
            to: constant.version,
            price,
        };
        self.amendments.push(amendment.clone());
        Some(amendment)
    }

    /// Look up a declared constant by name.
    #[must_use]
    pub fn constant(&self, name: &str) -> Option<&Constant> {
        self.constants.get(name)
    }

    /// Recorded amendments in declaration order.
    #[must_use]
    pub fn amendments(&self) -> &[Amendment] {
        &self.amendments
    }

    /// Number of declared constants.
    #[must_use]
    pub fn len(&self) -> usize {
        self.constants.len()
    }

    /// Whether zero constants are declared.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.constants.is_empty()
    }
}
