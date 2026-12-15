macro_rules! opaque_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name {
            value: String,
        }

        impl $name {
            /// Creates an opaque identifier.
            pub fn new(value: impl Into<String>) -> Self {
                Self {
                    value: value.into(),
                }
            }

            /// Returns the opaque identifier.
            pub fn as_str(&self) -> &str {
                &self.value
            }
        }
    };
}

opaque_id!(UserId, "An opaque internal member id.");
opaque_id!(DownstreamKeyId, "An opaque downstream key id.");
opaque_id!(TeamId, "An opaque team id.");
