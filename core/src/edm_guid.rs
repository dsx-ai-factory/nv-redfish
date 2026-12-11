// SPDX-FileCopyrightText: Copyright (c) 2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
// SPDX-License-Identifier: Apache-2.0
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

use std::fmt;
use std::str::FromStr;

use serde::de::value::{BytesDeserializer, SeqAccessDeserializer};
use serde::de::{Error as DeError, SeqAccess, Visitor};
use serde::ser::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::{Error as UuidError, Uuid};

/// A client-side `Edm.Guid` value.
///
/// Use [`FromStr`] to parse a string that must contain a valid UUID.
///
/// JSON GUIDs are strings. Valid UUIDs serialize as lowercase, hyphenated
/// strings. Deserializing a malformed string discards the original text.
/// For a malformed GUID, [`Self::as_uuid`] returns `None`, and display and
/// human-readable Serde serialization use an empty string. In Serde's
/// non-human-readable mode, valid GUIDs use the representation of [`Uuid`],
/// and serializing a malformed GUID returns an error.
///
/// # Examples
///
/// ```
/// use nv_redfish_core::EdmGuid;
/// use uuid::Uuid;
///
/// let uuid = Uuid::nil();
/// let guid = EdmGuid::from(uuid);
/// assert_eq!(guid.as_uuid(), Some(&uuid));
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EdmGuid(GuidInternal);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum GuidInternal {
    Value(Uuid),
    Malformed,
}

impl EdmGuid {
    /// Returns the parsed UUID, if present.
    #[must_use]
    pub const fn as_uuid(&self) -> Option<&Uuid> {
        match &self.0 {
            GuidInternal::Value(uuid) => Some(uuid),
            GuidInternal::Malformed => None,
        }
    }
}

impl From<Uuid> for EdmGuid {
    fn from(uuid: Uuid) -> Self {
        Self(GuidInternal::Value(uuid))
    }
}

impl FromStr for EdmGuid {
    type Err = UuidError;

    /// Parses a UUID string.
    ///
    /// # Errors
    ///
    /// Returns the UUID parse error if the string is malformed.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(value).map(Self::from)
    }
}

impl fmt::Debug for EdmGuid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, formatter)
    }
}

impl fmt::Display for EdmGuid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            GuidInternal::Value(uuid) => fmt::Display::fmt(uuid, formatter),
            GuidInternal::Malformed => formatter.write_str(""),
        }
    }
}

impl Serialize for EdmGuid {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            GuidInternal::Value(uuid) => uuid.serialize(serializer),
            GuidInternal::Malformed if serializer.is_human_readable() => {
                serializer.serialize_str("")
            }
            GuidInternal::Malformed => Err(S::Error::custom(
                "malformed GUIDs require a human-readable serializer",
            )),
        }
    }
}

impl<'de> Deserialize<'de> for EdmGuid {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if deserializer.is_human_readable() {
            deserializer.deserialize_str(GuidVisitor)
        } else {
            Uuid::deserialize(deserializer).map(Self::from)
        }
    }
}

struct GuidVisitor;

impl<'de> Visitor<'de> for GuidVisitor {
    type Value = EdmGuid;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a GUID string")
    }

    fn visit_str<E: DeError>(self, value: &str) -> Result<EdmGuid, E> {
        Ok(value.parse().unwrap_or(EdmGuid(GuidInternal::Malformed)))
    }

    // Preserve the byte inputs accepted by Uuid through Serde value adapters.
    fn visit_bytes<E: DeError>(self, value: &[u8]) -> Result<EdmGuid, E> {
        Uuid::deserialize(BytesDeserializer::new(value)).map(EdmGuid::from)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<EdmGuid, A::Error> {
        Uuid::deserialize(SeqAccessDeserializer::new(seq)).map(EdmGuid::from)
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error as StdError;

    use super::*;

    use bincode_next::config;
    use bincode_next::serde::{decode_from_slice, encode_to_vec};
    use serde::de::value::{Error as ValueError, SeqDeserializer};

    #[test]
    fn valid_guid_uses_uuid_value_and_wire_format() -> Result<(), Box<dyn StdError>> {
        let valid = "A1A2A3A4B1B2C1C2D1D2D3D4D5D6D7D8";
        let uuid = Uuid::parse_str(valid)?;
        let expected = "a1a2a3a4-b1b2-c1c2-d1d2-d3d4d5d6d7d8";
        let json = serde_json::to_string(valid)?;

        let guid: EdmGuid = serde_json::from_str(&json)?;
        let copied = guid;

        assert_eq!(guid, EdmGuid::from(uuid));
        assert_eq!(guid.as_uuid(), Some(&uuid));
        assert_eq!(guid, valid.parse::<EdmGuid>()?);
        assert_eq!(guid.to_string(), expected);
        assert_eq!(serde_json::to_string(&copied)?, format!("\"{expected}\""));

        Ok(())
    }

    #[test]
    fn malformed_guid_serializes_as_empty_string() -> Result<(), serde_json::Error> {
        for value in ["", "$DEVICE_UUID", " \u{00e9}\n "] {
            let json = serde_json::to_string(value)?;

            let guid: EdmGuid = serde_json::from_str(&json)?;
            let owned: EdmGuid = serde_json::from_value(value.into())?;

            assert_eq!(guid.as_uuid(), None, "{value:?}");
            assert_eq!(owned, guid, "{value:?}");
            assert!(value.parse::<EdmGuid>().is_err());
        }

        let malformed: EdmGuid = serde_json::from_value("$DEVICE_UUID".into())?;

        assert_eq!(malformed.to_string(), "");
        assert_eq!(serde_json::to_value(malformed)?, "");

        Ok(())
    }

    #[test]
    fn serde_value_adapters_preserve_uuid_bytes() -> Result<(), ValueError> {
        let uuid = Uuid::from_u128(0xa1a2_a3a4_b1b2_c1c2_d1d2_d3d4_d5d6_d7d8);
        let bytes = uuid.as_bytes();

        let from_bytes = EdmGuid::deserialize(BytesDeserializer::new(bytes))?;
        let from_sequence = EdmGuid::deserialize(SeqDeserializer::new(bytes.iter().copied()))?;

        assert_eq!(from_bytes, EdmGuid::from(uuid));
        assert_eq!(from_sequence, EdmGuid::from(uuid));

        Ok(())
    }

    #[test]
    fn binary_serde_preserves_uuid_bytes_and_rejects_malformed_strings(
    ) -> Result<(), Box<dyn StdError>> {
        let config = config::standard();
        let uuid = Uuid::from_u128(0xa1a2_a3a4_b1b2_c1c2_d1d2_d3d4_d5d6_d7d8);
        let guid = EdmGuid::from(uuid);
        let malformed: EdmGuid = serde_json::from_value("$DEVICE_UUID".into())?;

        let uuid_bytes = encode_to_vec(uuid, config)?;
        let guid_bytes = encode_to_vec(guid, config)?;

        let (decoded, consumed) = decode_from_slice::<EdmGuid, _>(&uuid_bytes, config)?;

        assert_eq!(guid_bytes, uuid_bytes);
        assert_eq!(decoded, guid);
        assert_eq!(consumed, uuid_bytes.len());
        assert!(encode_to_vec(malformed, config).is_err());

        Ok(())
    }

    #[test]
    fn guid_rejects_non_string_json() -> Result<(), serde_json::Error> {
        for json in [
            "null",
            "true",
            "7",
            "[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]",
            "{}",
        ] {
            let value = serde_json::from_str(json)?;

            assert!(serde_json::from_str::<EdmGuid>(json).is_err(), "{}", json);

            assert!(
                serde_json::from_value::<EdmGuid>(value).is_err(),
                "{}",
                json
            );
        }

        Ok(())
    }
}
