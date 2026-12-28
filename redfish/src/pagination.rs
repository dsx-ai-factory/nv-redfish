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

//! Read all pages when constructing a collection so synchronous link accessors
//! see the same members as eager readers. Each page keeps its own cache entry.

use crate::{Error, NvBmc};
use nv_redfish_core::{Bmc, CollectionPage, NavProperty, ODataId};
use serde::de::{DeserializeOwned, Error as DeError};
use std::collections::HashSet;
use std::iter::once;
use std::sync::Arc;

const MAX_PAGES: usize = 1000;

pub struct Pages<C> {
    pub(crate) first: Arc<C>,
    rest: Vec<Arc<C>>,
}

impl<C: CollectionPage> Pages<C> {
    #[allow(dead_code)] // enabled by individual resource features
    pub(crate) fn members(&self) -> impl Iterator<Item = &C::Member> {
        once(&self.first)
            .chain(&self.rest)
            .flat_map(|page| page.members())
    }
}

impl<B: Bmc> NvBmc<B> {
    #[allow(dead_code)] // enabled by individual resource features
    pub(crate) async fn get_collection<C>(&self, nav: &NavProperty<C>) -> Result<Pages<C>, Error<B>>
    where
        C: CollectionPage + DeserializeOwned + 'static,
    {
        let first = nav.get(self.as_ref()).await.map_err(Error::from)?;
        self.collection_pages(nav.id(), first).await
    }

    #[cfg(feature = "impl-nv-bmc-expand")]
    pub(crate) async fn expand_collection<C>(
        &self,
        nav: &NavProperty<C>,
    ) -> Result<Pages<C>, Error<B>>
    where
        C: CollectionPage + nv_redfish_core::Expandable,
    {
        let first = self.expand_property(nav).await?;
        self.collection_pages(nav.id(), first).await
    }

    async fn collection_pages<C>(
        &self,
        requested: &ODataId,
        first: Arc<C>,
    ) -> Result<Pages<C>, Error<B>>
    where
        C: CollectionPage + DeserializeOwned + 'static,
    {
        let mut pages = Pages {
            first,
            rest: Vec::new(),
        };
        let mut seen = HashSet::new();
        let mut current = None;
        while let Some(link) = pages.rest.last().unwrap_or(&pages.first).next_link() {
            if seen.len() + 1 >= MAX_PAGES {
                return Err(invalid_page("page limit exceeded"));
            }
            // Resolve query-only continuations against the last request.
            // The collection's @odata.id can be the same on every page.
            let mut id = link.to_string();
            if id.starts_with('?') {
                if id.len() == 1 {
                    return Err(invalid_page("empty continuation query"));
                }
                let base = current.as_ref().unwrap_or(requested).to_string();
                id.insert_str(0, base.split('?').next().unwrap_or_default());
            }
            if !id.starts_with('/')
                || id.starts_with("//")
                || id.contains(['#', '\\'])
                || id.chars().any(char::is_control)
            {
                return Err(invalid_page("expected a root-relative next link"));
            }
            let next = ODataId::from(id);
            if &next == requested || !seen.insert(next.clone()) {
                return Err(invalid_page("repeated page"));
            }
            let page = self.as_ref().get::<C>(&next).await.map_err(Error::from)?;
            if page.odata_type() != pages.first.odata_type() {
                return Err(invalid_page("collection type changed"));
            }
            pages.rest.push(page);
            current = Some(next);
        }
        Ok(pages)
    }
}

// Report invalid response metadata without echoing opaque continuation tokens.
fn invalid_page<B: Bmc>(reason: &str) -> Error<B> {
    Error::Json(DeError::custom(reason))
}
