use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[cfg_attr(
    feature = "schema",
    derive(utoipa::ToSchema),
    schema(as = FilterOperator)
)]
pub enum Operator {
    #[serde(rename = "eq")]
    Is,
    #[serde(rename = "ne")]
    IsNot,
    #[serde(rename = "ct")]
    Contains,
    #[serde(rename = "ol")]
    Matches,
    #[serde(rename = "il")]
    OneOf,
    #[serde(rename = "ni")]
    NoneOf,
    #[serde(rename = "ge")]
    AtLeast,
    #[serde(rename = "le")]
    AtMost,
    #[serde(rename = "bt")]
    Between,
    #[serde(rename = "nn")]
    Present,
    #[serde(rename = "nl")]
    Missing,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
enum Arity {
    None,
    One,
    Pair,
    List,
}

#[derive(Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub(super) struct Description {
    label: &'static str,
    arity: Arity,
    suggest: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<&'static str>,
}

impl Operator {
    pub const TEXT: &[Self] = &[
        Self::Is,
        Self::IsNot,
        Self::Contains,
        Self::Matches,
        Self::OneOf,
        Self::NoneOf,
        Self::Present,
        Self::Missing,
    ];
    pub const NUMBER: &[Self] = &[
        Self::Is,
        Self::IsNot,
        Self::AtLeast,
        Self::AtMost,
        Self::Between,
        Self::OneOf,
        Self::NoneOf,
        Self::Present,
        Self::Missing,
    ];
    pub const CHOICE: &[Self] = &[Self::Is, Self::IsNot, Self::OneOf, Self::NoneOf];
    pub const LINK: &[Self] = &[
        Self::Is,
        Self::IsNot,
        Self::OneOf,
        Self::NoneOf,
        Self::Present,
        Self::Missing,
    ];

    pub(super) fn opposite(self) -> Option<Self> {
        match self {
            Self::IsNot => Some(Self::Is),
            Self::NoneOf => Some(Self::OneOf),
            Self::Missing => Some(Self::Present),
            _ => None,
        }
    }

    pub(super) fn accepts(self, values: usize) -> bool {
        match self.arity() {
            Arity::None => values == 0,
            Arity::One => values == 1,
            Arity::Pair => values == 2,
            Arity::List => values > 0,
        }
    }

    pub(super) fn describe(self) -> Description {
        Description {
            label: self.label(),
            arity: self.arity(),
            suggest: matches!(self, Self::Is | Self::IsNot),
            hint: match self {
                Self::OneOf | Self::NoneOf => {
                    Some(r"Separate values with commas. Use \, for a literal comma.")
                }
                Self::Matches => Some(
                    r"Use abc* for a prefix or *abc for a suffix. * matches any text, ? matches one character. Use \* or \? for literal symbols.",
                ),
                _ => None,
            },
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Is => "is",
            Self::IsNot => "is not",
            Self::Contains => "contains",
            Self::Matches => "matches",
            Self::OneOf => "is one of",
            Self::NoneOf => "is not one of",
            Self::AtLeast => "at least",
            Self::AtMost => "at most",
            Self::Between => "between",
            Self::Present => "is present",
            Self::Missing => "is missing",
        }
    }

    fn arity(self) -> Arity {
        match self {
            Self::Present | Self::Missing => Arity::None,
            Self::Between => Arity::Pair,
            Self::OneOf | Self::NoneOf => Arity::List,
            _ => Arity::One,
        }
    }
}
