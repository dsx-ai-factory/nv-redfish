// SPDX-FileCopyrightText: Copyright (c) 2025 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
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

use crate::patch_support::JsonValue;
use crate::Error;
use nv_redfish_core::repair::decode;
use nv_redfish_core::Bmc;
use serde::Deserialize;

/// A collection member as it came, for the collection quirks that decide
/// on a member before it is deserialized.
#[derive(Deserialize)]
#[serde(transparent)]
pub struct Payload(JsonValue);

impl Payload {
    /// Repair expanded documents here. References are repaired after the GET.
    pub(crate) fn parse<T, B>(
        &self,
        repair: Option<fn(JsonValue) -> JsonValue>,
    ) -> Result<T, Error<B>>
    where
        T: for<'de> Deserialize<'de>,
        B: Bmc,
    {
        let mut value = self.0.clone();
        if let Some(repair) = repair {
            let reference = value
                .as_object()
                .is_some_and(|obj| obj.len() == 1 && obj.contains_key("@odata.id"));
            if !reference {
                value = repair(value);
            }
        }
        decode(value).map_err(Error::Decode)
    }

    /// Apply the platform's ID filter before decoding potentially invalid members.
    pub(crate) fn matches_id(&self, keep: fn(&str) -> bool) -> bool {
        self.0
            .get("@odata.id")
            .and_then(JsonValue::as_str)
            .is_some_and(keep)
    }
}
