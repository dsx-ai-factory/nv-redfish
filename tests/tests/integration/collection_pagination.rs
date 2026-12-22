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
//! Pagination annotations on generated client collections.

use futures_util::FutureExt;
use nv_redfish::pagination::{PageError, Pages};
use nv_redfish::schema::computer_system_collection::ComputerSystemCollection;
use nv_redfish::schema::memory_collection::MemoryCollection;
use nv_redfish_core::CollectionPage;
use nv_redfish_core::ODataId;
use nv_redfish_tests::{Bmc, Expect};
use serde_json::json;
use serde_json::Value;
use std::future::{pending, ready};
use url::Url;

#[test]
fn reads_collection_annotations_without_changing_the_member_list() {
    let next = "/systems/1/memory?$skiptoken=a%2Bb";
    let page: MemoryCollection = serde_json::from_value(json!({
        "@odata.id": "/systems/1/memory",
        "@odata.type": "#MemoryCollection.MemoryCollection",
        "Name": "Memory",
        "Members": [{"@odata.id": "/systems/1/memory/1"}],
        "Members@odata.nextLink": next,
        "Members@odata.count": 12
    }))
    .expect("valid page");
    assert!(!format!("{page:?}").contains("a%2Bb"));
    assert_eq!(page.members_next_link.as_ref().unwrap().to_string(), next);
    assert_eq!(page.members.len(), 1);
    assert_eq!(page.members_count, Some(12));
}

#[test]
fn distinguishes_missing_count_from_zero() {
    let mut document = json!({
        "@odata.id": "/systems",
        "@odata.type": "#ComputerSystemCollection.ComputerSystemCollection",
        "Name": "Systems",
        "Members": []
    });
    let page: ComputerSystemCollection = serde_json::from_value(document.clone()).expect("unpaged");
    assert_eq!(page.members_count, None);
    assert_eq!(page.members_next_link, None);
    document["Members@odata.count"] = json!(0);
    document["Members@odata.nextLink"] = json!(null);
    let page: ComputerSystemCollection = serde_json::from_value(document).expect("empty page");
    assert_eq!(page.members_count, Some(0));
    assert_eq!(page.members_next_link, None);
}

fn pages() -> Pages<MemoryCollection> {
    Pages::new(ODataId::from("/systems/1/memory".to_owned()))
}

fn document(members: Vec<Value>, next: Option<&str>) -> Value {
    json!({
        "@odata.id": "/systems/1/memory",
        "@odata.type": "#MemoryCollection.MemoryCollection",
        "Name": "Memory",
        "Members": members,
        "Members@odata.nextLink": next,
        "Members@odata.count": 1
    })
}

fn page(next: Option<&str>) -> MemoryCollection {
    serde_json::from_value(document(vec![json!({"@odata.id":"/memory/1"})], next)).unwrap()
}

#[tokio::test]
async fn follows_the_requested_uri_one_page_at_a_time() {
    let bmc = Bmc::default();
    let mut pages = pages();
    bmc.expect(Expect::get(
        "/systems/1/memory",
        document(vec![json!({"@odata.id":"/memory/1"})], Some("pages/2")),
    ));
    let first = pages.next(&bmc).await.unwrap().unwrap();
    assert_eq!(first.members().len(), 1);
    assert_eq!(first.member_count(), Some(1));
    // Reaching the advertised count and an empty intermediate page are
    // both insufficient to stop. The canonical @odata.id stays constant.
    bmc.expect(Expect::get(
        "/systems/1/pages/2",
        document(vec![], Some("?$skiptoken=a%2Bb%26c")),
    ));
    assert!(pages
        .next(&bmc)
        .await
        .unwrap()
        .unwrap()
        .members()
        .is_empty());
    bmc.expect(Expect::get(
        "/systems/1/pages/2?$skiptoken=a%2Bb%26c",
        document(vec![json!({"@odata.id":"/memory/2"})], None),
    ));
    let last = pages.next(&bmc).await.unwrap().unwrap();
    assert_eq!(last.members()[0].id().to_string(), "/memory/2");
    assert!(pages.next(&bmc).await.unwrap().is_none());
}

#[tokio::test]
async fn continues_from_the_requested_page_without_refetching_it() {
    let bmc = Bmc::default();
    let requested = ODataId::from("/alias/memory?$expand=.".to_owned());
    let first = page(Some("?cursor=2"));
    let mut pages = Pages::from_page(requested.clone(), &first).with_limit(3);
    let cancelled = pages.next_with(|_| pending::<Result<MemoryCollection, ()>>());
    assert!(cancelled.now_or_never().is_none());
    bmc.expect(Expect::get(
        "/alias/memory?cursor=2",
        document(vec![], Some("?$expand=.")),
    ));
    assert!(pages.next(&bmc).await.unwrap().is_some());
    assert!(matches!(pages.next(&bmc).await, Err(PageError::Cycle)));
    assert!(pages.next(&bmc).await.unwrap().is_none());

    let mut limited = Pages::from_page(requested.clone(), &first).with_limit(1);
    assert!(matches!(limited.next(&bmc).await, Err(PageError::Limit)));
    let mut done = Pages::from_page(requested, &page(None));
    assert!(done.next(&bmc).await.unwrap().is_none());
}

#[tokio::test]
async fn resumed_pages_keep_the_first_type_and_origin() {
    let mut pages = Pages::from_page(
        ODataId::from("https://bmc.example/alias/memory".to_owned()),
        &page(Some("https://bmc.example/alias/memory?cursor=2")),
    )
    .with_endpoint(Url::parse("https://bmc.example").unwrap());
    let result = pages
        .next_with(|id| {
            assert_eq!(id.to_string(), "/alias/memory?cursor=2");
            let mut other = page(None);
            other.odata_type = "#ProcessorCollection.ProcessorCollection".to_owned();
            ready(Ok::<_, ()>(other))
        })
        .await;
    assert!(matches!(result, Err(PageError::TypeMismatch)));
}

#[tokio::test]
async fn without_an_endpoint_only_relative_references_are_accepted() {
    for link in [
        "https://bmc.example/memory",
        "https://redfish.invalid/memory",
        "//redfish.invalid/memory",
        "https:memory",
        " //bmc.example/memory",
    ] {
        let mut pages = Pages::from_page(ODataId::from("/memory".to_owned()), &page(Some(link)));
        assert!(matches!(
            pages.next(&Bmc::default()).await,
            Err(PageError::InvalidLink)
        ));
        assert!(pages.next(&Bmc::default()).await.unwrap().is_none());
    }
}

#[tokio::test]
async fn a_custom_fetcher_keeps_previous_results_on_failure() {
    let mut pages = pages().with_endpoint(Url::parse("https://bmc.example").unwrap());
    let first = pages
        .next_with(|id| {
            assert_eq!(id.to_string(), "/systems/1/memory");
            ready(Ok::<_, &str>(page(Some(
                "https://bmc.example/memory?cursor=2",
            ))))
        })
        .await
        .unwrap()
        .unwrap();
    let failed = pages
        .next_with(|id| {
            assert_eq!(id.to_string(), "/memory?cursor=2");
            ready(Err::<MemoryCollection, _>("/memory?cursor=secret"))
        })
        .await;
    let error = failed.unwrap_err();
    assert_eq!(error, PageError::Fetch("/memory?cursor=secret"));
    assert!(!format!("{error:?} {error}").contains("secret"));
    assert_eq!(first.members()[0].id().to_string(), "/memory/1");
    assert!(pages.next(&Bmc::default()).await.unwrap().is_none());
}

#[tokio::test]
async fn checks_continuations_before_calling_the_fetcher() {
    for (next, limit, expected) in [
        ("/systems/1/./memory", 2, PageError::Cycle),
        ("?page=2", 1, PageError::Limit),
        ("//other.example/page", 2, PageError::InvalidLink),
        (
            "https://bmc.example:443@other.example/page",
            2,
            PageError::InvalidLink,
        ),
        ("http://bmc.example/page", 2, PageError::InvalidLink),
        ("/a/..//elsewhere", 2, PageError::InvalidLink),
        ("/page#fragment", 2, PageError::InvalidLink),
        ("/page\\bad", 2, PageError::InvalidLink),
        ("/page\n", 2, PageError::InvalidLink),
    ] {
        let mut pages = pages()
            .with_endpoint(Url::parse("https://bmc.example").unwrap())
            .with_limit(limit);
        let first = pages
            .next_with(|_| ready(Ok::<_, ()>(page(Some(next)))))
            .await
            .unwrap();
        assert!(first.is_some());
        let result = pages
            .next_with(|_| ready(Err::<MemoryCollection, _>(())))
            .await;
        assert_eq!(result.unwrap_err(), expected, "{}", next);
        assert!(pages.next(&Bmc::default()).await.unwrap().is_none());
    }
}

#[tokio::test]
async fn cancelling_a_pending_fetch_does_not_advance_the_cursor() {
    let mut pages = pages().with_limit(1);
    let request = pages.next_with(|_| pending::<Result<MemoryCollection, ()>>());
    assert!(request.now_or_never().is_none());
    let page = pages
        .next_with(|id| {
            assert_eq!(id.to_string(), "/systems/1/memory");
            ready(Ok::<_, ()>(page(None)))
        })
        .await
        .unwrap();
    assert!(page.is_some());
    assert!(pages.next(&Bmc::default()).await.unwrap().is_none());
}

#[tokio::test]
async fn http_preserves_opaque_queries_and_rejects_a_different_collection() {
    use nv_redfish::bmc_http::{reqwest::Client, BmcCredentials, CacheSettings, HttpBmc};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let endpoint = Url::parse(&server.uri()).unwrap();
    let bmc = HttpBmc::new(
        Client::new().unwrap(),
        endpoint.clone(),
        BmcCredentials::new("test".into(), "test".into()),
        CacheSettings::default(),
    );
    let uri = "/systems/1/memory";
    let token = "$skiptoken=a%2Bb%26c";
    let mut other = document(vec![], None);
    other["@odata.type"] = json!("#ProcessorCollection.ProcessorCollection");
    for (query, body) in [
        (None, document(vec![], Some("?$skiptoken=a%2Bb%26c"))),
        (Some(token), other),
    ] {
        Mock::given(method("GET"))
            .and(path(uri))
            .and(move |req: &wiremock::Request| req.url.query() == query)
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(1)
            .mount(&server)
            .await;
    }

    let mut pages =
        Pages::<MemoryCollection>::new(ODataId::from(uri.to_owned())).with_endpoint(endpoint);
    assert!(pages.next(&bmc).await.unwrap().is_some());
    assert!(matches!(
        pages.next(&bmc).await,
        Err(PageError::TypeMismatch)
    ));
    assert!(pages.next(&bmc).await.unwrap().is_none());
}

#[test]
fn malformed_annotations_fail_decoding() {
    for (key, bad) in [
        ("Members@odata.nextLink", json!(42)),
        ("Members@odata.count", json!(-1)),
    ] {
        let mut body = document(vec![], None);
        body[key] = bad;
        assert!(serde_json::from_value::<MemoryCollection>(body).is_err());
    }
}
