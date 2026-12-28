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

//! Sometimes Redfish implementations do not perfectly match the CSDL
//! specification. What a document says is repaired by `nv-redfish-quirks`
//! on every read through [`NvBmc`](crate::NvBmc), event streams included;
//! this module keeps the collection member filters and the one repair
//! decided per resource.

/// Redfish collection related patches.
#[cfg(feature = "patch-collection")]
mod collection;
#[cfg(feature = "patch-collection")]
mod payload;

#[cfg(feature = "patch-collection")]
#[doc(inline)]
pub use serde_json::Value as JsonValue;

#[cfg(any(feature = "computer-systems", feature = "managers"))]
pub use collection::CollectionMembers;
#[cfg(feature = "patch-collection")]
#[doc(inline)]
pub use payload::Payload;
