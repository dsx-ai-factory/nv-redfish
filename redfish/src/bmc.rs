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

//! BMC implementaion that takes in account protocol features.  That
//! is built on top of core BMC.
//!
//! A collection is read with the members of every page: a service can split
//! a collection into pages and link each page to the next with
//! `Members@odata.nextLink` (DSP0266, partial results).

use crate::error::NextLinkRejection;
use crate::protocol_features::ExpandQueryFeatures;
use crate::Error;
use crate::ProtocolFeatures;
use nv_redfish_core::repair::decode;
use nv_redfish_core::Bmc;
use nv_redfish_core::DecodeError;
use nv_redfish_core::EntityTypeRef;
use nv_redfish_core::FilterQuery;
use nv_redfish_core::ModificationResponse;
use nv_redfish_core::NavProperty;
use nv_redfish_core::ODataETag;
use nv_redfish_core::ODataId;
use nv_redfish_core::Raw;
use nv_redfish_quirks::BmcQuirks;
use nv_redfish_quirks::CompatBmc;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Map;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;

#[cfg(feature = "impl-nv-bmc-expand")]
use nv_redfish_core::query::ExpandQuery;
#[cfg(feature = "impl-nv-bmc-expand")]
use nv_redfish_core::Expandable;

/// The annotation that links a page of a collection to the next page.
const NEXT_LINK: &str = "Members@odata.nextLink";

/// The most pages one read of a collection reads. A service that links past
/// them is treated as looping.
pub const MAX_COLLECTION_PAGES: usize = 1000;

pub struct NvBmc<B: Bmc> {
    /// Every request goes through the compatibility layer, so the wrappers
    /// get the platform's and the caller's repairs.
    bmc: CompatBmc<B>,
    protocol_features: Arc<ProtocolFeatures>,
    pub(crate) quirks: Arc<BmcQuirks>,
}

impl<B: Bmc> NvBmc<B> {
    pub(crate) fn new(bmc: CompatBmc<B>, protocol_features: ProtocolFeatures) -> Self {
        Self {
            quirks: Arc::clone(bmc.quirks()),
            bmc,
            protocol_features: protocol_features.into(),
        }
    }

    pub(crate) fn replace_bmc(self, bmc: Arc<B>) -> Self {
        Self {
            bmc: self.bmc.replace_inner(bmc),
            protocol_features: self.protocol_features,
            quirks: self.quirks,
        }
    }

    pub(crate) fn restrict_expand(self) -> Self {
        Self {
            bmc: self.bmc,
            protocol_features: ProtocolFeatures {
                expand: ExpandQueryFeatures {
                    expand_all: false,
                    no_links: false,
                },
            }
            .into(),
            quirks: self.quirks,
        }
    }

    #[allow(dead_code)] // feature-enabled func
    pub const fn as_ref(&self) -> &CompatBmc<B> {
        &self.bmc
    }

    /// The compatibility layer.
    pub(crate) fn compat(&self) -> CompatBmc<B> {
        self.bmc.clone()
    }

    /// The optimal `$expand` query the service supports, if any.
    #[cfg(feature = "impl-nv-bmc-expand")]
    fn expand_query(&self) -> Option<ExpandQuery> {
        if self.protocol_features.expand.no_links {
            // Prefer no links expand.
            Some(ExpandQuery::no_links())
        } else if self.protocol_features.expand.expand_all {
            Some(ExpandQuery::all())
        } else {
            None
        }
    }

    /// Expand navigation property with optimal available method.
    ///
    /// For a collection, use [`Self::expand_collection`].
    ///
    /// # Errors
    ///
    /// Returns `Error::Bmc` if failed to send request to the BMC, or
    /// `Error::Decode` if the repaired document did not deserialize.
    ///
    #[cfg(feature = "impl-nv-bmc-expand")]
    #[allow(dead_code)] // feature-enabled func
    pub async fn expand_property<T>(&self, nav: &NavProperty<T>) -> Result<Arc<T>, Error<B>>
    where
        T: Expandable,
    {
        if let Some(optimal_query) = self.expand_query() {
            nav.expand(&self.bmc, optimal_query)
                .await
                .map_err(Error::from)?
                .get(&self.bmc)
                .await
                .map_err(Error::from)
        } else {
            // if query is not suported.
            nav.get(&self.bmc).await.map_err(Error::from)
        }
    }

    /// Read the collection `nav` as [`Self::expand_property`] does, with
    /// the members of every page.
    ///
    /// The first page is expanded when the service supports it. Later pages
    /// are read as their links name them; see [`Self::get_collection`].
    ///
    /// # Errors
    ///
    /// Returns `Error::Bmc` if a page cannot be read, `Error::Decode` if the
    /// collection or a page does not deserialize, or
    /// `Error::NextLinkRejected` if a next link is not followed.
    #[cfg(feature = "impl-nv-bmc-expand")]
    pub async fn expand_collection<T>(&self, nav: &NavProperty<T>) -> Result<Arc<T>, Error<B>>
    where
        T: Expandable,
    {
        let Some(optimal_query) = self.expand_query() else {
            return self.get_collection(nav).await;
        };
        let request = with_query(nav.id(), &optimal_query.to_query_string());
        let first = self
            .bmc
            .expand::<Raw>(nav.id(), optimal_query)
            .await
            .map_err(Error::from)?;
        let collection = self
            .with_later_pages(nav.id(), Some(request), first)
            .await?;
        // A reply that is only a reference is read again, every page of it.
        let collection = decode::<NavProperty<T>>(collection).map_err(Error::Decode)?;
        self.get_collection(&collection).await
    }

    /// Read the collection `nav` with the members of every page.
    ///
    /// When the service splits the collection into pages, each page links
    /// to the next with `Members@odata.nextLink`. Each page is read on its
    /// own, with the platform's repairs, and its members are added to the
    /// first page's. A relative link resolves against the URI the page was
    /// requested with. Every page is read from this BMC: a link that names
    /// a host is read by its path and query, and a link whose path does not
    /// start with exactly one `/` is rejected. A link that leads back to a
    /// page already read, or past [`MAX_COLLECTION_PAGES`] pages, fails the
    /// read, and so does a page of another type, a page that is not an
    /// object, or a page whose `Members` is not a list or whose next link is
    /// not a string. A member listed more than once is kept once, at its
    /// first listing, and a page whose `Members` is null or missing adds
    /// none.
    ///
    /// A collection that `nav` holds inline is returned as it is, unless it
    /// links to a next page: then it is read again by its `@odata.id`.
    ///
    /// # Errors
    ///
    /// Returns `Error::Bmc` if a page cannot be read, `Error::Decode` if the
    /// collection or a page does not deserialize, or
    /// `Error::NextLinkRejected` if a next link is not followed.
    #[allow(dead_code)] // feature-enabled func
    pub async fn get_collection<T>(&self, nav: &NavProperty<T>) -> Result<Arc<T>, Error<B>>
    where
        T: EntityTypeRef + for<'de> Deserialize<'de> + 'static,
    {
        if matches!(nav, NavProperty::Expanded(_))
            && next_link_of(nav.members_next_link())
                .map_err(Error::Decode)?
                .is_none()
        {
            return nav.get(&self.bmc).await.map_err(Error::from);
        }
        // A reference, or an inline collection that links to a next page.
        // The inline one is read again from its first page rather than
        // continued: a service need not keep pages consistent over time
        // (DSP0266, section 7.2.2), and the pages of one fresh sequence give
        // members that hang together. Its typed members could not be merged
        // with pages read as `Raw` anyway.
        let first = self.bmc.get::<Raw>(nav.id()).await.map_err(Error::from)?;
        let collection = self.with_later_pages(nav.id(), None, first).await?;
        decode(collection).map(Arc::new).map_err(Error::Decode)
    }

    /// Read the collection `nav` filtered by `query`, with the members of
    /// every page. Later pages are read as their links name them; see
    /// [`Self::get_collection`].
    ///
    /// # Errors
    ///
    /// Returns `Error::Bmc` if a page cannot be read, `Error::Decode` if the
    /// collection or a page does not deserialize, or
    /// `Error::NextLinkRejected` if a next link is not followed.
    #[allow(dead_code)] // feature-enabled func
    pub async fn filter_collection<T>(
        &self,
        nav: &NavProperty<T>,
        query: FilterQuery,
    ) -> Result<Arc<T>, Error<B>>
    where
        T: EntityTypeRef + for<'de> Deserialize<'de> + 'static,
    {
        // The request as a transport sends it, with the filter percent-encoded.
        let request = query
            .expression()
            .map(|filter| with_query(nav.id(), &format!("$filter={}", percent_encoded(&filter))));
        let first = self
            .bmc
            .filter::<Raw>(nav.id(), query)
            .await
            .map_err(Error::from)?;
        let collection = self.with_later_pages(nav.id(), request, first).await?;
        decode(collection).map(Arc::new).map_err(Error::Decode)
    }

    /// `first`, the first page of the collection `id` as read by
    /// `request` (`id` with the read's query, if it had one), with the
    /// members of the pages it links to. A first page without a next link
    /// is returned as it came.
    async fn with_later_pages(
        &self,
        id: &ODataId,
        request: Option<String>,
        first: Arc<Raw>,
    ) -> Result<Value, Error<B>> {
        let mut collection = into_value(first);
        let Some(mut link) = next_link_of(collection.get(NEXT_LINK)).map_err(Error::Decode)? else {
            return Ok(collection);
        };
        // A relative link resolves against the URI its page was requested
        // with. The first page counts as read under that URI and its id, so
        // a link back to it is caught before it is sent.
        let mut base = request.unwrap_or_else(|| id.to_string());
        let mut read: HashSet<String> = [id.to_string(), base.clone()]
            .iter()
            .map(|page| page_key(page))
            .collect();
        let collection_type = odata_type(&collection).map(unversioned);
        let mut pages = 1;
        let mut members = Vec::new();
        loop {
            let rejected = |reason| Error::NextLinkRejected {
                collection: id.clone(),
                link: link.clone(),
                reason,
            };
            let next = resolve_next_link(&base, &link)
                .ok_or_else(|| rejected(NextLinkRejection::NotAPath))?;
            if !read.insert(page_key(&next.to_string())) {
                return Err(rejected(NextLinkRejection::RepeatsPage));
            }
            if pages >= MAX_COLLECTION_PAGES {
                return Err(rejected(NextLinkRejection::TooManyPages));
            }
            let raw = self.bmc.get::<Raw>(&next).await.map_err(Error::from)?;
            pages += 1;
            let page: Map<String, Value> = decode(into_value(raw)).map_err(Error::Decode)?;
            let page = Value::Object(page);
            if let (Some(expected), Some(found)) = (&collection_type, odata_type(&page)) {
                if *expected != unversioned(found) {
                    return Err(rejected(NextLinkRejection::OtherType));
                }
            }
            let page: Page = decode(page).map_err(Error::Decode)?;
            members.extend(page.members.into_iter().flatten());
            match page.next_link.filter(|link| !link.is_empty()) {
                Some(next_link) => link = next_link,
                None => break,
            }
            base = next.to_string();
        }
        add_members(&mut collection, members);
        Ok(collection)
    }

    /// Fetch `id` and deserialize the response body into `T`.
    ///
    /// For resources no schema describes as an entity; the body may omit
    /// `@odata.id`.
    ///
    /// # Errors
    ///
    /// Returns `Error::Bmc` if fetching the resource fails, or
    /// `Error::Decode` if the body does not deserialize into `T`.
    #[allow(dead_code)] // feature-enabled func
    pub async fn get_raw<T: DeserializeOwned>(&self, id: &ODataId) -> Result<T, Error<B>> {
        let raw = NavProperty::<Raw>::new_reference(id.clone())
            .get(&self.bmc)
            .await
            .map_err(Error::from)?;
        let body = Arc::try_unwrap(raw).map_or_else(|raw| raw.value().clone(), Raw::into_value);
        decode(body).map_err(Error::Decode)
    }

    /// Update the resource at `id`, sending `etag` as `If-Match`.
    ///
    /// The platform's protocol quirks apply in the compatibility layer: on
    /// BMCs that reject their own ETags the transport sends `If-Match: *`,
    /// and on BMCs that accept a staged change with a `202` naming no task,
    /// that `202` reads as an empty response.
    ///
    /// # Errors
    ///
    /// Returns `Error::Bmc` if the update fails, or `Error::Decode` if the
    /// reply does not deserialize into `R`.
    #[allow(dead_code)] // feature-enabled func
    pub(crate) async fn update<V, R>(
        &self,
        id: &ODataId,
        etag: Option<&ODataETag>,
        update: &V,
    ) -> Result<ModificationResponse<R>, Error<B>>
    where
        V: Sync + Send + Serialize,
        R: Send + Sync + for<'de> Deserialize<'de>,
    {
        self.bmc.update(id, etag, update).await.map_err(Error::from)
    }
}

// Implementing Clone because derive requires B to be Clone but NvBmc
// doesn't require it.
impl<B: Bmc> Clone for NvBmc<B> {
    fn clone(&self) -> Self {
        Self {
            bmc: self.bmc.clone(),
            protocol_features: self.protocol_features.clone(),
            quirks: self.quirks.clone(),
        }
    }
}

/// What the read of a collection takes from a page after the first: its
/// members and its link to the next page. A page whose fields have the
/// wrong JSON types fails the read, rather than look like the last page.
#[derive(Deserialize)]
struct Page {
    #[serde(rename = "Members", default)]
    members: Option<Vec<Value>>,
    #[serde(rename = "Members@odata.nextLink", default)]
    next_link: Option<String>,
}

/// The next link a page carries as `link`. A null or empty link names no
/// other page; a link that is not a string does not decode.
fn next_link_of(link: Option<&Value>) -> Result<Option<String>, DecodeError> {
    let mut page = Map::new();
    page.insert(NEXT_LINK.to_owned(), link.cloned().unwrap_or(Value::Null));
    decode::<Page>(Value::Object(page)).map(|page| page.next_link.filter(|link| !link.is_empty()))
}

/// A page read as `Raw`; a transport that does not cache hands over the
/// only reference.
fn into_value(raw: Arc<Raw>) -> Value {
    Arc::try_unwrap(raw).map_or_else(|raw| raw.value().clone(), Raw::into_value)
}

fn odata_type(page: &Value) -> Option<&str> {
    page.get("@odata.type").and_then(Value::as_str)
}

/// `odata_type` without its version segment: `#Chassis.v1_23_0.Chassis`
/// is `#Chassis.Chassis`.
fn unversioned(odata_type: &str) -> String {
    odata_type
        .split('.')
        .filter(|segment| {
            !segment
                .strip_prefix('v')
                .is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit()))
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// `id` with `query` added, as a transport adds the query of an expanded
/// or filtered read.
fn with_query(id: &ODataId, query: &str) -> String {
    let id = id.to_string();
    let separator = if id.contains('?') { '&' } else { '?' };
    format!("{id}{separator}{query}")
}

/// `value` percent-encoded as a transport puts a query value in a URI:
/// every octet but the unreserved characters.
fn percent_encoded(value: &str) -> String {
    value
        .bytes()
        .map(|octet| {
            if is_unreserved(octet) {
                char::from(octet).to_string()
            } else {
                format!("%{octet:02X}")
            }
        })
        .collect()
}

/// An unreserved character of RFC 3986, section 2.3.
fn is_unreserved(octet: u8) -> bool {
    octet.is_ascii_alphanumeric() || b"-._~".contains(&octet)
}

/// The page `link` names, resolved against `base`, the URI the page that
/// holds it was requested with, as a relative reference (RFC 3986, section
/// 5.2), without its fragment. Every page is read from the BMC, so a link
/// with a scheme or a host is read by its path and query. `None` for a
/// link whose path, normalized, does not start with exactly one `/`: a
/// transport that resolves `//host/...` as a URI reference would read it
/// from that host. That includes a link with a scheme and no absolute path,
/// such as a URN. `None` too for a link that holds a backslash or an ASCII
/// control character, neither of which a URI holds: a URL parser may read
/// a backslash as `/`, or drop a control character. A space, which some
/// services leave unencoded in a query, is read as `%20`.
fn resolve_next_link(base: &str, link: &str) -> Option<ODataId> {
    if link.chars().any(|c| c == '\\' || c.is_ascii_control()) {
        return None;
    }
    let link = link.replace(' ', "%20");
    let link = link.split_once('#').map_or(link.as_str(), |(link, _)| link);
    let (reference, query) = split_query(link);
    let path = path_on_bmc(reference)?;
    let (base_path, base_query) = split_query(base);
    let (path, query) = if path.is_empty() {
        (base_path.to_owned(), query.or(base_query))
    } else if path.starts_with('/') {
        (remove_dot_segments(path), query)
    } else {
        let merged = match base_path.rsplit_once('/') {
            Some((directory, _)) => format!("{directory}/{path}"),
            None => path.to_owned(),
        };
        (remove_dot_segments(&merged), query)
    };
    let normalized = page_key(&path);
    if !normalized.starts_with('/') || normalized.starts_with("//") {
        return None;
    }
    Some(ODataId::from(match query {
        Some(query) => format!("{path}?{query}"),
        None => path,
    }))
}

/// The path of `reference` without its scheme and host, if it has them.
/// `None` for a reference with a scheme and no absolute path.
fn path_on_bmc(reference: &str) -> Option<&str> {
    // A scheme ends with `:` in the first segment.
    let scheme = reference
        .split('/')
        .next()
        .is_some_and(|segment| segment.contains(':'));
    let rest = if scheme {
        reference
            .split_once(':')
            .map_or(reference, |(_, rest)| rest)
    } else {
        reference
    };
    if let Some(host_and_path) = rest.strip_prefix("//") {
        // The path starts at the first `/` after the host.
        return Some(
            host_and_path
                .find('/')
                .map_or("/", |start| &host_and_path[start..]),
        );
    }
    if scheme && !rest.starts_with('/') {
        return None;
    }
    Some(rest)
}

fn split_query(reference: &str) -> (&str, Option<&str>) {
    reference
        .split_once('?')
        .map_or((reference, None), |(path, query)| (path, Some(query)))
}

/// `path`, an absolute path, without its `.` and `..` segments (RFC 3986,
/// section 5.2.4).
fn remove_dot_segments(path: &str) -> String {
    let mut output = Vec::new();
    let mut segments = path.split('/').peekable();
    while let Some(segment) = segments.next() {
        if segment != "." && segment != ".." {
            output.push(segment);
            continue;
        }
        // The empty segment before the first `/` is the root, which stays.
        if segment == ".." && output.len() > 1 {
            output.pop();
        }
        // A path that ends with a dot segment names a directory.
        if segments.peek().is_none() {
            output.push("");
        }
    }
    output.join("/")
}

/// `page` as the read compares pages, normalized as RFC 3986, section
/// 6.2.2, describes: percent-encoded unreserved characters decoded, other
/// percent-encodings in uppercase, and dot segments removed. A reserved
/// character and its percent-encoding stay different, as they can mean
/// different things to the service.
fn page_key(page: &str) -> String {
    let mut normalized = String::with_capacity(page.len());
    let mut rest = page;
    while let Some(at) = rest.find('%') {
        normalized.push_str(&rest[..at]);
        let escape = rest
            .get(at + 1..at + 3)
            .filter(|hex| hex.bytes().all(|digit| digit.is_ascii_hexdigit()));
        match escape.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(octet) if is_unreserved(octet) => normalized.push(char::from(octet)),
            Some(_) => {
                normalized.push('%');
                normalized.push_str(&rest[at + 1..at + 3].to_ascii_uppercase());
            }
            None => {
                normalized.push('%');
                rest = &rest[at + 1..];
                continue;
            }
        }
        rest = &rest[at + 3..];
    }
    normalized.push_str(rest);
    let (path, query) = split_query(&normalized);
    let path = remove_dot_segments(path);
    match query {
        Some(query) => format!("{path}?{query}"),
        None => path,
    }
}

/// Adds `members`, listed by the pages after `collection`, its first page,
/// to its `Members`. A member listed more than once, on any page, is kept
/// at its first listing.
fn add_members(collection: &mut Value, members: Vec<Value>) {
    let Some(fields) = collection.as_object_mut() else {
        return;
    };
    fields.remove(NEXT_LINK);
    let listed = fields.entry("Members").or_insert(Value::Null);
    if listed.is_null() {
        *listed = Value::Array(Vec::new());
    }
    if let Value::Array(listed) = listed {
        let mut ids = HashSet::new();
        listed.extend(members);
        listed.retain(|member| member_id(member).is_none_or(|id| ids.insert(id)));
    }
}

fn member_id(member: &Value) -> Option<String> {
    member
        .get("@odata.id")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::page_key;
    use super::resolve_next_link;

    fn resolve(base: &str, link: &str) -> Option<String> {
        resolve_next_link(base, link).map(|id| id.to_string())
    }

    #[test]
    fn a_next_link_resolves_against_its_page() {
        let base = "/redfish/v1/Chassis?$skip=2";
        for (link, resolved) in [
            ("/redfish/v1/Chassis?$skip=4", "/redfish/v1/Chassis?$skip=4"),
            ("?$skip=4", "/redfish/v1/Chassis?$skip=4"),
            ("Chassis?$skip=4", "/redfish/v1/Chassis?$skip=4"),
            ("../v1/Chassis?$skip=4", "/redfish/v1/Chassis?$skip=4"),
            ("./Chassis/./?$skip=4", "/redfish/v1/Chassis/?$skip=4"),
            ("/redfish/v1/Chassis/../../../..", "/"),
            (
                "/redfish/v1/Chassis?$skip=4#page",
                "/redfish/v1/Chassis?$skip=4",
            ),
            ("#page", "/redfish/v1/Chassis?$skip=2"),
            ("Chassis", "/redfish/v1/Chassis"),
            // A space left unencoded is read encoded.
            (
                "?$filter=Created gt 2026",
                "/redfish/v1/Chassis?$filter=Created%20gt%202026",
            ),
        ] {
            assert_eq!(resolve(base, link).as_deref(), Some(resolved), "{link}");
        }
    }

    #[test]
    fn a_next_link_with_a_scheme_or_a_host_is_read_by_its_path() {
        for (link, resolved) in [
            (
                "https://bmc.example/redfish/v1/Chassis?$skip=2",
                "/redfish/v1/Chassis?$skip=2",
            ),
            (
                "http://127.0.0.1:8443/redfish/v1/Chassis?$skip=2#page",
                "/redfish/v1/Chassis?$skip=2",
            ),
            (
                "//bmc.example/redfish/v1/../v1/Chassis?$skip=2",
                "/redfish/v1/Chassis?$skip=2",
            ),
            ("https://bmc.example?$skip=2", "/?$skip=2"),
        ] {
            assert_eq!(
                resolve("/redfish/v1/Chassis", link).as_deref(),
                Some(resolved),
                "{link}"
            );
        }
    }

    #[test]
    fn a_next_link_that_could_leave_the_bmc_is_not_resolved() {
        for (base, link) in [
            ("/redfish/v1/Chassis", "urn:redfish:Chassis"),
            ("/redfish/v1/Chassis", "mailto:admin@bmc.example"),
            (
                "/redfish/v1/Chassis",
                "https://bmc.example//other.example/redfish/v1/Chassis",
            ),
            ("/redfish/v1/Chassis", "/%2e%2e//other.example/redfish/v1"),
            ("/Chassis", ".//other.example/redfish/v1"),
            ("/redfish/v1/Chassis", "/\\other.example/redfish/v1/Chassis"),
            ("/redfish/v1/Chassis", "?$skip=2\\"),
            ("/redfish/v1/Chassis", "/redfish/v1/Chassis?$skip=2\t"),
            ("/redfish/v1/Chassis", "/redfish/v1/Chassis?$skip=\u{7f}2"),
            ("/redfish/v1/Chassis", "/redfish/v1/Chassis?$skip=2\n"),
        ] {
            assert_eq!(resolve(base, link), None, "{link}");
        }
    }

    #[test]
    fn pages_compare_as_rfc_3986_normalizes_them() {
        // Unreserved characters and their encodings, hex in either case,
        // and dot segments.
        for (one, other) in [
            ("/redfish/v1/%7Eold/Chassis", "/redfish/v1/~old/Chassis"),
            ("/redfish/v1/%7eold/Chassis", "/redfish/v1/~old/Chassis"),
            ("/redfish/v1/%2e/Chassis", "/redfish/v1/Chassis"),
            (
                "/redfish/v1/Chassis?$skiptoken=%2f",
                "/redfish/v1/Chassis?$skiptoken=%2F",
            ),
        ] {
            assert_eq!(page_key(one), page_key(other), "{one}");
        }
        // A reserved character and its encoding are different pages.
        for (one, other) in [
            (
                "/redfish/v1/Chassis?$skiptoken=a%26b%3D2",
                "/redfish/v1/Chassis?$skiptoken=a&b=2",
            ),
            (
                "/redfish/v1/Chassis?%24skip=2",
                "/redfish/v1/Chassis?$skip=2",
            ),
        ] {
            assert_ne!(page_key(one), page_key(other), "{one}");
        }
        // What is not an encoded octet stays as it is.
        assert_eq!(page_key("/a?b=100%&c=%zz%4"), "/a?b=100%&c=%zz%4");
    }
}
