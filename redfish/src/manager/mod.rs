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

//! Manager entities and collections.
//!
//! This module provides types for working with Redfish Manager resources.

mod item;
#[cfg(feature = "manager-network-protocol")]
mod network_protocol;

use crate::core::NavProperty;
use crate::patch_support::CollectionMembers;
use crate::schema::manager_collection::ManagerCollection as ManagerCollectionSchema;
use crate::Error;
use crate::NvBmc;
use crate::ServiceRoot;
use nv_redfish_core::Bmc;

pub use item::Manager;
#[cfg(feature = "manager-network-protocol")]
pub use network_protocol::ManagerNetworkProtocol;
#[cfg(feature = "manager-network-protocol")]
pub use network_protocol::ManagerNetworkProtocolUpdate;

#[doc(inline)]
pub use crate::schema::manager::ManagerUpdate;
#[doc(inline)]
pub use crate::schema::manager::ResetToDefaultsType as ManagerResetToDefaultsType;

/// Manager collection.
///
/// Provides functions to access collection members.
pub struct ManagerCollection<B: Bmc> {
    bmc: NvBmc<B>,
    collection: CollectionMembers<ManagerCollectionSchema>,
}

impl<B: Bmc> ManagerCollection<B> {
    /// Create a new manager collection handle.
    pub(crate) async fn new(
        bmc: &NvBmc<B>,
        root: &ServiceRoot<B>,
    ) -> Result<Option<Self>, Error<B>> {
        if let Some(collection_ref) = &root.root.managers {
            bmc.expand_members(collection_ref, bmc.quirks.filter_manager_odata_ids(), None)
                .await
                .map(Some)
        } else if bmc.quirks.bug_missing_root_nav_properties() {
            bmc.expand_members(
                &NavProperty::new_reference(format!("{}/Managers", root.root.odata_id).into()),
                None,
                None,
            )
            .await
            .map(Some)
        } else {
            Ok(None)
        }
        .map(|c| {
            c.map(|collection| Self {
                bmc: bmc.clone(),
                collection,
            })
        })
    }

    /// List managers from all pages in service order.
    ///
    /// # Errors
    ///
    /// Returns an error if fetching manager data fails.
    pub async fn members(&self) -> Result<Vec<Manager<B>>, Error<B>> {
        let mut members = Vec::new();
        for m in self.collection.iter() {
            members.push(Manager::new(&self.bmc, m).await?);
        }
        Ok(members)
    }
}
