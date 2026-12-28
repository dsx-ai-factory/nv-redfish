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

use crate::pagination::Pages;
use crate::patch_support::JsonValue;
use crate::patch_support::Payload;
use crate::schema::resource::ResourceCollection;
use crate::Error;
use crate::NvBmc;
use nv_redfish_core::Bmc;
use nv_redfish_core::CollectionInfo;
use nv_redfish_core::CollectionPage;
use nv_redfish_core::EntityTypeRef;
use nv_redfish_core::Expandable;
use nv_redfish_core::NavProperty;
use nv_redfish_core::ODataETag;
use nv_redfish_core::ODataId;
use serde::Deserialize;

/// Keep ordinary typed pages intact. Only repaired collections need a new
/// list of members, since filtering and repair happen before decoding.
pub enum CollectionMembers<C: CollectionPage> {
    Typed(Pages<C>),
    Patched(Vec<C::Member>),
}

impl<C: CollectionPage> CollectionMembers<C> {
    pub(crate) fn iter(&self) -> impl Iterator<Item = &C::Member> {
        let (pages, patched) = match self {
            Self::Typed(pages) => (Some(pages), &[][..]),
            Self::Patched(members) => (None, members.as_slice()),
        };
        pages.into_iter().flat_map(Pages::members).chain(patched)
    }
}

impl<B: Bmc> NvBmc<B> {
    pub(crate) async fn expand_members<C>(
        &self,
        nav: &NavProperty<C>,
        filter: Option<fn(&str) -> bool>,
        repair: Option<fn(JsonValue) -> JsonValue>,
    ) -> Result<CollectionMembers<C>, Error<B>>
    where
        C: CollectionPage + Expandable,
        C::Member: for<'de> Deserialize<'de>,
    {
        if filter.is_none() && repair.is_none() {
            return self
                .expand_collection(nav)
                .await
                .map(CollectionMembers::Typed);
        }

        let raw = NavProperty::<Collection>::new_reference(nav.id().clone());
        let pages = self.expand_collection(&raw).await?;
        pages
            .members()
            .filter(|member| filter.is_none_or(|keep| member.matches_id(keep)))
            .map(|member| member.parse(repair))
            .collect::<Result<Vec<_>, _>>()
            .map(CollectionMembers::Patched)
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

impl CollectionPage for Collection {
    type Member = Payload;
    fn collection_info(&self) -> CollectionInfo<'_, Self::Member> {
        CollectionInfo {
            odata_type: &self.base.odata_type,
            members: &self.members,
            members_count: self.base.members_count,
            next_link: self.base.members_next_link.as_ref(),
        }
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
