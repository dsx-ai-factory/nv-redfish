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
use std::mem::replace;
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
            .flat_map(|page| page.collection_info().members)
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
        let first = pages.first.collection_info();
        if first.next_link.is_none() {
            return Ok(pages);
        }
        let mut state = PaginationState::new(requested.clone());
        let mut next = state.advance(first.next_link).map_err(invalid_page)?;
        while let Some(id) = next {
            let page = self.as_ref().get::<C>(id).await.map_err(Error::from)?;
            let info = page.collection_info();
            if info.odata_type != first.odata_type {
                return Err(invalid_page("collection type changed"));
            }
            next = state.advance(info.next_link).map_err(invalid_page)?;
            pages.rest.push(page);
        }
        Ok(pages)
    }
}

struct PaginationState {
    current: ODataId,
    visited: HashSet<ODataId>,
}

impl PaginationState {
    fn new(current: ODataId) -> Self {
        Self {
            current,
            visited: HashSet::new(),
        }
    }

    fn advance(&mut self, next_link: Option<&ODataId>) -> Result<Option<&ODataId>, &'static str> {
        let Some(link) = next_link else {
            return Ok(None);
        };
        if self.visited.len() + 1 >= MAX_PAGES {
            return Err("page limit exceeded");
        }
        // The collection's @odata.id can be the same on every page.
        // Resolve a query against the last request instead.
        let mut id = link.to_string();
        if id.starts_with('?') {
            if id.len() == 1 {
                return Err("empty continuation query");
            }
            let base = self.current.to_string();
            id.insert_str(0, base.split('?').next().unwrap_or_default());
        }
        if !id.starts_with('/')
            || id.starts_with("//")
            || id.contains(['#', '\\'])
            || id.chars().any(char::is_control)
        {
            return Err("expected a root-relative next link");
        }
        self.visited
            .insert(replace(&mut self.current, ODataId::from(id)));
        if self.visited.contains(&self.current) {
            return Err("repeated page");
        }
        Ok(Some(&self.current))
    }
}

// Report invalid response metadata without echoing opaque continuation tokens.
fn invalid_page<B: Bmc>(reason: &str) -> Error<B> {
    Error::Json(DeError::custom(reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_queries_against_the_last_request_and_detects_cycles() {
        let first = ODataId::from("/systems".to_owned());
        let mut state = PaginationState::new(first.clone());
        let second = ODataId::from("/pages?token=old".to_owned());
        assert_eq!(state.advance(Some(&second)), Ok(Some(&second)));
        let query = ODataId::from("?token=a%2Bb".to_owned());
        let third = ODataId::from("/pages?token=a%2Bb".to_owned());
        assert_eq!(state.advance(Some(&query)), Ok(Some(&third)));
        assert_eq!(state.advance(Some(&first)), Err("repeated page"));
    }

    #[test]
    fn accepts_exactly_the_page_limit() {
        let mut state = PaginationState::new(ODataId::service_root());
        for n in 2..=MAX_PAGES {
            let page = ODataId::from(format!("/pages/{n}"));
            assert_eq!(state.advance(Some(&page)), Ok(Some(&page)));
        }
        assert_eq!(state.advance(None), Ok(None));
        assert_eq!(
            state.advance(Some(&ODataId::service_root())),
            Err("page limit exceeded")
        );
    }
}
