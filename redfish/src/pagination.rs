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

//! Lazy traversal of typed Redfish collections (feature `pagination`).
//!
//! Each call fetches at most one page. Member reads, deduplication, retries,
//! concurrency and deadlines remain with the caller. The pager keeps the
//! requested URIs for cycle detection and never retains previous responses.
//!
//! ```no_run
//! use nv_redfish::core::{Bmc, CollectionPage, ODataId};
//! use nv_redfish::pagination::{PageError, Pages};
//! use serde::de::DeserializeOwned;
//! use url::Url;
//!
//! async fn read<B: Bmc, C: CollectionPage + DeserializeOwned + 'static>(
//!     bmc: &B, endpoint: Url, first: ODataId,
//! ) -> Result<(), PageError<B::Error>> {
//!     let mut pages = Pages::<C>::new(endpoint, first);
//!     while let Some(page) = pages.next(bmc).await? {
//!         for member in page.members() {
//!             // Schedule a member read here if needed.
//!             let id = member.id();
//!         }
//!     }
//!     Ok(())
//! }
//! ```

use nv_redfish_core::{Bmc, CollectionPage, ODataId};
use serde::de::DeserializeOwned;
use std::borrow::Borrow;
use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::future::Future;
use std::marker::PhantomData;
use std::sync::Arc;
use url::{Position, Url};

/// Failure while resolving or fetching a collection page.
#[derive(PartialEq, Eq)]
#[non_exhaustive]
pub enum PageError<E> {
    /// A link was invalid or would leave the configured BMC.
    InvalidLink,
    /// The service linked to a previously requested page.
    Cycle,
    /// The page budget would be exceeded.
    Limit,
    /// A later page reported a different `@odata.type`.
    TypeMismatch,
    /// The caller's fetch operation failed. Inspect the source with care as
    /// transport errors can contain continuation tokens.
    Fetch(E),
}

impl<E> fmt::Display for PageError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLink => f.write_str("invalid collection page link"),
            Self::Cycle => f.write_str("repeated collection page"),
            Self::Limit => f.write_str("collection page limit reached"),
            Self::TypeMismatch => f.write_str("collection type changed between pages"),
            Self::Fetch(_) => f.write_str("collection page read failed"),
        }
    }
}

impl<E> fmt::Debug for PageError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl<E: Error + 'static> Error for PageError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Fetch(err) => Some(err),
            _ => None,
        }
    }
}

/// A cursor for one collection. The first request counts toward the limit.
/// Exhaustion and errors are terminal. Dropping an unfinished read leaves
/// the cursor at the same page.
pub struct Pages<C> {
    base: Url,
    next: Option<ODataId>,
    seen: HashSet<Url>,
    collection_type: Option<String>,
    limit: usize,
    page: PhantomData<fn() -> C>,
}

impl<C: CollectionPage> Pages<C> {
    /// Start at `first`, resolving relative links against the BMC endpoint
    /// and then against each requested page. No I/O occurs until the first read.
    #[must_use]
    pub fn new(endpoint: Url, first: ODataId) -> Self {
        Self {
            base: endpoint,
            next: Some(first),
            seen: HashSet::new(),
            collection_type: None,
            limit: 1000,
            page: PhantomData,
        }
    }

    /// Set the maximum number of page reads (default 1000).
    #[must_use]
    pub const fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    /// Fetch the next page through the supplied BMC.
    ///
    /// # Errors
    /// See [`Self::next_with`] for link, page and fetch errors.
    pub async fn next<B: Bmc>(&mut self, bmc: &B) -> Result<Option<Arc<C>>, PageError<B::Error>>
    where
        C: DeserializeOwned + 'static,
    {
        self.next_with(|id| async move { bmc.get::<C>(&id).await })
            .await
    }

    /// Fetch one page with a caller-supplied operation, for example a dispatcher.
    /// The operation receives a root-relative URI including the query and can
    /// return an owned page or an `Arc`. A next link is checked only on the
    /// following call so a bad continuation cannot discard a valid page.
    ///
    /// # Errors
    /// Fails on an invalid or repeated link, a page limit violation, a change
    /// in `@odata.type`, or a failed fetch. The member count is advisory.
    pub async fn next_with<P, E, F>(
        &mut self,
        fetch: impl FnOnce(ODataId) -> F,
    ) -> Result<Option<P>, PageError<E>>
    where
        P: Borrow<C>,
        F: Future<Output = Result<P, E>>,
    {
        let Some(link) = &self.next else {
            return Ok(None);
        };
        let url = self.resolve(link).inspect_err(|_| self.next = None)?;
        // Commit the cursor only after the await so cancellation can retry this page.
        let result = fetch(ODataId::from(url[Position::BeforePath..].to_owned())).await;
        self.next = None;
        let page = result.map_err(PageError::Fetch)?;
        let current = page.borrow();
        let expected = self
            .collection_type
            .get_or_insert_with(|| current.odata_type().to_owned());
        if expected != current.odata_type() {
            return Err(PageError::TypeMismatch);
        }
        self.next = current.next_link().cloned();
        self.seen.insert(url.clone());
        self.base = url;
        Ok(Some(page))
    }

    fn resolve<E>(&self, link: &ODataId) -> Result<Url, PageError<E>> {
        if self.seen.len() >= self.limit {
            return Err(PageError::Limit);
        }
        let link = link.to_string();
        if link.trim().is_empty()
            || link.contains(['\\', '#'])
            || link.chars().any(char::is_control)
        {
            return Err(PageError::InvalidLink);
        }
        let url = self.base.join(&link).map_err(|_| PageError::InvalidLink)?;
        if !matches!(url.scheme(), "http" | "https")
            || url.origin() != self.base.origin()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path().starts_with("//")
        {
            return Err(PageError::InvalidLink);
        }
        if self.seen.contains(&url) {
            return Err(PageError::Cycle);
        }
        Ok(url)
    }
}
