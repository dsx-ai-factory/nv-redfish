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

use crate::patch_support::FilterFn;
use crate::patch_support::Payload;
use crate::patch_support::ReadPatchFn;
use crate::schema::resource::Oem;
use crate::schema::resource::ResourceCollection;
use crate::schema::SettingsAnnotations;
use crate::Error;
use crate::NvBmc;
use nv_redfish_core::Bmc;
use nv_redfish_core::EntityTypeRef;
use nv_redfish_core::Expandable;
use nv_redfish_core::NavProperty;
use nv_redfish_core::ODataETag;
use nv_redfish_core::ODataId;
use serde::Deserialize;
use std::sync::Arc;

/// Trait for collections whose members a quirk shapes before they are
/// deserialized: members to leave out or the one repair decided per
/// resource (`patch_fn`). Member documents are
/// otherwise already repaired by the compatibility layer.
///
/// Example of usage is in `ManagerCollection` implementation.
pub trait CollectionWithPatch<T, M, B>
where
    T: Expandable + 'static,
    M: EntityTypeRef + for<'de> Deserialize<'de>,
    B: Bmc,
{
    fn convert_patched(base: ResourceCollection, members: Vec<NavProperty<M>>) -> T;

    #[cfg(feature = "computer-systems")]
    async fn get_collection(
        bmc: &NvBmc<B>,
        nav: &NavProperty<T>,
        filter_fn: &FilterFn,
    ) -> Result<Arc<T>, Error<B>> {
        let collection = NavProperty::<Collection>::new_reference(nav.id().clone())
            .get(bmc.as_ref())
            .await?;
        let members = collection.members(None, Some(filter_fn))?;
        Ok(Arc::new(Self::convert_patched(collection.base(), members)))
    }

    async fn expand_collection(
        bmc: &NvBmc<B>,
        nav: &NavProperty<T>,
        patch_fn: Option<&ReadPatchFn>,
        filter_fn: Option<&FilterFn>,
    ) -> Result<Arc<T>, Error<B>> {
        if patch_fn.is_some() || filter_fn.is_some() {
            // Patches are not free so we keep separate branch for
            // patched collections only having this cost on systems
            // that requires to pay the price.
            let patched_collection_ref = NavProperty::<Collection>::new_reference(nav.id().clone());
            let collection = bmc.expand_property(&patched_collection_ref).await?;
            let members = collection.members(patch_fn, filter_fn)?;
            Ok(Arc::new(Self::convert_patched(collection.base(), members)))
        } else {
            bmc.expand_property(nav).await
        }
    }
}

/// A collection read with its members as payloads.
#[derive(Deserialize)]
struct Collection {
    #[serde(flatten)]
    base: ResourceCollection,
    #[serde(rename = "Members", default)]
    members: Vec<Payload>,
}

impl Collection {
    fn base(&self) -> ResourceCollection {
        ResourceCollection {
            odata_id: self.base.odata_id.clone(),
            odata_etag: self.base.odata_etag.clone(),
            // Settings annotations are not supported for patched collections.
            settings_annotations: SettingsAnnotations::default(),
            odata_type: self.base.odata_type.clone(),
            members_next_link: self.base.members_next_link.clone(),
            members_count: self.base.members_count,
            description: self.base.description.clone(),
            name: self.base.name.clone(),
            oem: self.base.oem.as_ref().map(|oem| Oem {
                additional_properties: oem.additional_properties.clone(),
            }),
        }
    }

    fn members<T, B>(
        &self,
        patch_fn: Option<&ReadPatchFn>,
        filter_fn: Option<&FilterFn>,
    ) -> Result<Vec<NavProperty<T>>, Error<B>>
    where
        T: EntityTypeRef + for<'de> Deserialize<'de>,
        B: Bmc,
    {
        let patch_fn = patch_fn.map(AsRef::as_ref);
        let filter_fn = filter_fn.map(AsRef::as_ref);
        self.members
            .iter()
            .filter(|v| filter_fn.is_none_or(|ff| v.filter(ff)))
            .map(|v| patch_fn.map_or_else(|| v.parse(), |fp| v.to_target(fp)))
            .collect::<Result<Vec<_>, _>>()
    }
}

impl EntityTypeRef for Collection {
    fn odata_id(&self) -> &ODataId {
        self.base.odata_id()
    }
    fn etag(&self) -> Option<&ODataETag> {
        self.base.etag()
    }
}

impl Expandable for Collection {}

#[cfg(test)]
mod tests {
    use super::Collection;
    use nv_redfish_core::ODataId;
    use serde_json::json;

    #[test]
    fn rebuilding_a_patched_collection_keeps_pagination() {
        let page: Collection = serde_json::from_value(json!({
            "@odata.id": "/redfish/v1/Systems",
            "@odata.type": "#ComputerSystemCollection.ComputerSystemCollection",
            "Name": "Systems",
            "Members": [
                { "@odata.id": "/redfish/v1/Systems/1" },
                { "@odata.id": "/redfish/v1/Systems/2" }
            ],
            "Members@odata.count": 5,
            "Members@odata.nextLink": "/redfish/v1/Systems?$skip=2"
        }))
        .expect("patched collection");
        let base = page.base();
        assert_eq!(base.members_count, Some(5));
        assert_eq!(
            base.members_next_link,
            Some(ODataId::from("/redfish/v1/Systems?$skip=2".to_owned()))
        );
    }
}
