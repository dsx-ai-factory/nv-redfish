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

//! Collections that a service lists across pages linked with
//! `Members@odata.nextLink`, read through the HTTP transport: each page is
//! a request of its own, cached on its own `ETag`.

use std::error::Error as StdError;
use std::sync::Arc;

use nv_redfish::bmc_http::reqwest::Client;
use nv_redfish::bmc_http::BmcCredentials;
use nv_redfish::bmc_http::CacheSettings;
use nv_redfish::bmc_http::HttpBmc;
use nv_redfish::error::NextLinkRejection;
use nv_redfish::log_service::LogService;
use nv_redfish::Error;
use nv_redfish::ServiceRoot;
use nv_redfish_core::FilterQuery;
use nv_redfish_core::ODataId;
use nv_redfish_tests::ami_service_root;
use nv_redfish_tests::anonymous_1_9_service_root;
use nv_redfish_tests::ODATA_ID;
use nv_redfish_tests::ODATA_TYPE;
use serde_json::json;
use serde_json::Value;
use tokio::test;
use url::Url;
use wiremock::matchers::header;
use wiremock::matchers::method;
use wiremock::matchers::path;
use wiremock::matchers::query_param;
use wiremock::matchers::query_param_is_missing;
use wiremock::Mock;
use wiremock::MockServer;
use wiremock::Request;
use wiremock::Respond;
use wiremock::ResponseTemplate;

const CHASSIS: &str = "/redfish/v1/Chassis";

fn http(server: &MockServer) -> Result<Arc<HttpBmc<Client>>, Box<dyn StdError>> {
    Ok(Arc::new(HttpBmc::new(
        Client::new()?,
        Url::parse(&server.uri())?,
        BmcCredentials::new("root".into(), "password".into()),
        CacheSettings::default(),
    )))
}

fn chassis(id: &str) -> Value {
    json!({
        ODATA_ID: format!("{CHASSIS}/{id}"),
        ODATA_TYPE: "#Chassis.v1_22_0.Chassis",
        "Id": id,
        "Name": format!("Chassis {id}"),
        "ChassisType": "RackMount",
    })
}

fn page(members: Vec<Value>, next_link: Option<&str>) -> Value {
    let mut page = json!({
        ODATA_ID: CHASSIS,
        ODATA_TYPE: "#ChassisCollection.ChassisCollection",
        "Name": "Chassis Collection",
        "Members": members,
        "Members@odata.count": 3,
    });
    if let Some(next_link) = next_link {
        page["Members@odata.nextLink"] = json!(next_link);
    }
    page
}

fn link(id: &str) -> Value {
    json!({ ODATA_ID: format!("{CHASSIS}/{id}") })
}

async fn mount_root(server: &MockServer, root: Value) {
    Mock::given(method("GET"))
        .and(path("/redfish/v1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(root))
        .mount(server)
        .await;
}

async fn mount_members(server: &MockServer, ids: &[&str]) {
    for id in ids {
        Mock::given(method("GET"))
            .and(path(format!("{CHASSIS}/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(chassis(id)))
            .mount(server)
            .await;
    }
}

fn ids<'a>(paths: impl Iterator<Item = &'a ODataId>) -> Vec<String> {
    paths.map(ToString::to_string).collect()
}

#[test]
async fn chassis_links_and_members_cover_every_page() -> Result<(), Box<dyn StdError>> {
    // Platform under test: a Gigabyte HGX B300 host BMC (AMI, RtpVersion
    // 13.06), which lists its chassis 50 to a page. Its `$expand` is off,
    // so the collection is read as plain pages of links.
    let server = MockServer::start().await;
    let root_id = ODataId::service_root();
    mount_root(
        &server,
        ami_service_root(
            &root_id,
            "1.15.1",
            Some("13.06"),
            json!({ "Chassis": { ODATA_ID: CHASSIS } }),
        ),
    )
    .await;
    Mock::given(method("GET"))
        .and(path(CHASSIS))
        .and(query_param_is_missing("$skip"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            vec![link("1"), link("2")],
            Some("/redfish/v1/Chassis?$skip=2"),
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(CHASSIS))
        .and(query_param("$skip", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(vec![link("3")], None)))
        .mount(&server)
        .await;
    mount_members(&server, &["1", "2", "3"]).await;
    let expected = [
        "/redfish/v1/Chassis/1",
        "/redfish/v1/Chassis/2",
        "/redfish/v1/Chassis/3",
    ];
    let root = ServiceRoot::new(http(&server)?).await?;

    let links = root.chassis_links().await?.ok_or("chassis links")?;
    assert_eq!(ids(links.iter().map(|link| link.odata_id())), expected);

    let members = root.chassis().await?.ok_or("chassis")?.members().await?;
    let member_ids: Vec<_> = members
        .iter()
        .map(|chassis| chassis.raw().odata_id.to_string())
        .collect();
    assert_eq!(member_ids, expected);
    Ok(())
}

#[test]
async fn an_expanded_first_page_keeps_its_members_and_gains_the_linked_ones(
) -> Result<(), Box<dyn StdError>> {
    // Platform under test: a service that expands the first page but, like
    // the B300's AMI firmware, drops `$expand` from its next link.
    let server = MockServer::start().await;
    let root_id = ODataId::service_root();
    mount_root(
        &server,
        json!({
            ODATA_ID: &root_id,
            ODATA_TYPE: "#ServiceRoot.v1_13_0.ServiceRoot",
            "Id": "RootService",
            "Name": "Root Service",
            "Vendor": "Contoso",
            "ProtocolFeaturesSupported": { "ExpandQuery": { "NoLinks": true } },
            "Chassis": { ODATA_ID: CHASSIS },
            "Links": { "Sessions": { ODATA_ID: "/redfish/v1/SessionService/Sessions" } },
        }),
    )
    .await;
    Mock::given(method("GET"))
        .and(path(CHASSIS))
        .and(query_param("$expand", "."))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            vec![chassis("1"), chassis("2")],
            Some("/redfish/v1/Chassis?$skip=2"),
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(CHASSIS))
        .and(query_param("$skip", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(vec![link("3")], None)))
        .mount(&server)
        .await;
    // Only the member the later page links needs a read of its own.
    mount_members(&server, &["3"]).await;
    let root = ServiceRoot::new(http(&server)?).await?;

    let members = root.chassis().await?.ok_or("chassis")?.members().await?;

    let names: Vec<_> = members
        .iter()
        .map(|chassis| chassis.raw().name.to_string())
        .collect();
    assert_eq!(names, ["Chassis 1", "Chassis 2", "Chassis 3"]);
    Ok(())
}

/// A root that links the chassis and supports no `$expand`.
fn plain_root() -> Value {
    anonymous_1_9_service_root(
        &ODataId::service_root(),
        json!({ "Chassis": { ODATA_ID: CHASSIS } }),
    )
}

async fn chassis_links(
    root: &ServiceRoot<HttpBmc<Client>>,
) -> Result<Vec<String>, Box<dyn StdError>> {
    let links = root.chassis_links().await?.ok_or("chassis links")?;
    Ok(ids(links.iter().map(|link| link.odata_id())))
}

#[test]
async fn each_page_is_revalidated_with_its_own_etag() -> Result<(), Box<dyn StdError>> {
    let server = MockServer::start().await;
    mount_root(&server, plain_root()).await;
    let mut first = page(vec![link("1"), link("2")], Some("?$skip=2"));
    first["@odata.etag"] = json!("\"page-1\"");
    let mut second = page(vec![link("3")], None);
    second["@odata.etag"] = json!("\"page-2\"");
    // Each page is served once, then only revalidated: a second read of a
    // page that does not send its `ETag` finds no mock.
    for (skip, body, etag) in [
        (None, first, "\"page-1\""),
        (Some("2"), second, "\"page-2\""),
    ] {
        let matching = || {
            let mock = Mock::given(method("GET")).and(path(CHASSIS));
            match skip {
                Some(skip) => mock.and(query_param("$skip", skip)),
                None => mock.and(query_param_is_missing("$skip")),
            }
        };
        matching()
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        matching()
            .and(header("if-none-match", etag))
            .respond_with(ResponseTemplate::new(304))
            .expect(1)
            .mount(&server)
            .await;
    }
    let root = ServiceRoot::new(http(&server)?).await?;
    let expected = [
        "/redfish/v1/Chassis/1",
        "/redfish/v1/Chassis/2",
        "/redfish/v1/Chassis/3",
    ];

    assert_eq!(chassis_links(&root).await?, expected);
    assert_eq!(chassis_links(&root).await?, expected);
    Ok(())
}

/// A service whose every page of the chassis links to one more page.
struct EndlessPages;

impl Respond for EndlessPages {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let skip = request
            .url
            .query_pairs()
            .find(|(name, _)| name == "$skip")
            .and_then(|(_, value)| value.parse::<u64>().ok())
            .unwrap_or(0);
        let next = format!("?$skip={}", skip + 1);
        ResponseTemplate::new(200).set_body_json(page(vec![link(&skip.to_string())], Some(&next)))
    }
}

#[test]
async fn a_service_that_never_stops_linking_is_read_for_1000_pages() -> Result<(), Box<dyn StdError>>
{
    let server = MockServer::start().await;
    mount_root(&server, plain_root()).await;
    Mock::given(method("GET"))
        .and(path(CHASSIS))
        .respond_with(EndlessPages)
        .mount(&server)
        .await;
    let root = ServiceRoot::new(http(&server)?).await?;

    assert!(matches!(
        root.chassis_links().await,
        Err(Error::NextLinkRejected {
            reason: NextLinkRejection::TooManyPages,
            ..
        })
    ));
    let pages = server
        .received_requests()
        .await
        .ok_or("recorded requests")?
        .iter()
        .filter(|request| request.url.path() == CHASSIS)
        .count();
    assert_eq!(pages, 1000);
    Ok(())
}

/// A `GET` of `at`.
fn get(at: &str) -> wiremock::MockBuilder {
    Mock::given(method("GET")).and(path(at.to_owned()))
}

fn ok(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

const ENTRIES: &str = "/redfish/v1/Managers/1/LogServices/EventLog/Entries";

/// Mounts a manager with an event log whose entries live at `ENTRIES`,
/// and returns that log.
async fn event_log(server: &MockServer) -> Result<LogService<HttpBmc<Client>>, Box<dyn StdError>> {
    let managers = "/redfish/v1/Managers";
    let manager = "/redfish/v1/Managers/1";
    let log_services = "/redfish/v1/Managers/1/LogServices";
    let event_log = "/redfish/v1/Managers/1/LogServices/EventLog";
    mount_root(
        server,
        anonymous_1_9_service_root(
            &ODataId::service_root(),
            json!({ "Managers": { ODATA_ID: managers } }),
        ),
    )
    .await;
    for (at, body) in [
        (
            managers,
            json!({
                ODATA_ID: managers,
                ODATA_TYPE: "#ManagerCollection.ManagerCollection",
                "Name": "Manager Collection",
                "Members": [{ ODATA_ID: manager }],
            }),
        ),
        (
            manager,
            json!({
                ODATA_ID: manager,
                ODATA_TYPE: "#Manager.v1_16_0.Manager",
                "Id": "1",
                "Name": "Manager",
                "LogServices": { ODATA_ID: log_services },
            }),
        ),
        (
            log_services,
            json!({
                ODATA_ID: log_services,
                ODATA_TYPE: "#LogServiceCollection.LogServiceCollection",
                "Name": "Log Services",
                "Members": [{ ODATA_ID: event_log }],
            }),
        ),
        (
            event_log,
            json!({
                ODATA_ID: event_log,
                ODATA_TYPE: "#LogService.v1_0_0.LogService",
                "Id": "EventLog",
                "Name": "Event Log",
                "Entries": { ODATA_ID: ENTRIES },
            }),
        ),
    ] {
        get(at).respond_with(ok(body)).mount(server).await;
    }
    let root = ServiceRoot::new(http(server)?).await?;
    let manager = root
        .managers()
        .await?
        .ok_or("managers")?
        .members()
        .await?
        .pop()
        .ok_or("manager")?;
    Ok(manager
        .log_services()
        .await?
        .ok_or("log services")?
        .pop()
        .ok_or("event log")?)
}

/// A page of the log entries listing the entry `id`.
fn entries_page(id: &str, next_link: Option<&str>) -> Value {
    let mut page = json!({
        ODATA_ID: ENTRIES,
        ODATA_TYPE: "#LogEntryCollection.LogEntryCollection",
        "Name": "Log Entries",
        "Members": [{
            ODATA_ID: format!("{ENTRIES}/{id}"),
            ODATA_TYPE: "#LogEntry.v1_0_0.LogEntry",
            "Id": id,
            "Name": "Log Entry",
            "EntryType": "Event",
        }],
    });
    if let Some(next_link) = next_link {
        page["Members@odata.nextLink"] = json!(next_link);
    }
    page
}

fn critical() -> FilterQuery {
    FilterQuery::eq(&"Severity", "Critical")
}

#[test]
async fn filtered_log_entries_cover_every_page() -> Result<(), Box<dyn StdError>> {
    let server = MockServer::start().await;
    let event_log = event_log(&server).await?;
    // The first page is filtered; its next link carries the filter on.
    get(ENTRIES)
        .and(query_param("$filter", "Severity eq 'Critical'"))
        .and(query_param_is_missing("$skip"))
        .respond_with(ok(entries_page(
            "1",
            Some("?$filter=Severity%20eq%20%27Critical%27&$skip=1"),
        )))
        .expect(1)
        .mount(&server)
        .await;
    get(ENTRIES)
        .and(query_param("$filter", "Severity eq 'Critical'"))
        .and(query_param("$skip", "1"))
        .respond_with(ok(entries_page("2", None)))
        .expect(1)
        .mount(&server)
        .await;

    let filtered = event_log
        .filter_entries(critical())
        .await?
        .ok_or("entries")?;

    let entry_ids: Vec<_> = filtered.iter().map(|entry| entry.id.to_string()).collect();
    assert_eq!(entry_ids, ["1", "2"]);
    Ok(())
}

#[test]
async fn a_filtered_next_link_back_to_the_first_request_is_not_followed(
) -> Result<(), Box<dyn StdError>> {
    // The link names the filtered read itself, spelled as the service
    // encodes it: the entries are requested once.
    let server = MockServer::start().await;
    let event_log = event_log(&server).await?;
    get(ENTRIES)
        .and(query_param("$filter", "Severity eq 'Critical'"))
        .respond_with(ok(entries_page(
            "1",
            Some("?$filter=Severity%20eq%20%27Critical%27"),
        )))
        .expect(1)
        .mount(&server)
        .await;

    assert!(matches!(
        event_log.filter_entries(critical()).await,
        Err(Error::NextLinkRejected {
            reason: NextLinkRejection::RepeatsPage,
            ..
        })
    ));
    Ok(())
}

#[test]
async fn a_next_link_naming_a_host_is_read_from_the_bmc() -> Result<(), Box<dyn StdError>> {
    // The BMC's own address as a full URL and as a network-path reference,
    // and another host: each page is read from the BMC, and the other host
    // is never contacted.
    let elsewhere = MockServer::start().await;
    get(CHASSIS)
        .respond_with(ok(page(vec![link("elsewhere")], None)))
        .mount(&elsewhere)
        .await;
    for bmc_address in [true, false] {
        for network_path in [false, true] {
            let server = MockServer::start().await;
            mount_root(&server, plain_root()).await;
            let host = if bmc_address {
                server.uri()
            } else {
                elsewhere.uri()
            };
            let mut next_link = format!("{host}/redfish/v1/Chassis?$skip=2");
            if network_path {
                next_link = next_link.replacen("http:", "", 1);
            }
            get(CHASSIS)
                .and(query_param_is_missing("$skip"))
                .respond_with(ok(page(vec![link("1"), link("2")], Some(&next_link))))
                .expect(1)
                .mount(&server)
                .await;
            get(CHASSIS)
                .and(query_param("$skip", "2"))
                .respond_with(ok(page(vec![link("3")], None)))
                .expect(1)
                .mount(&server)
                .await;
            let root = ServiceRoot::new(http(&server)?).await?;

            assert_eq!(
                chassis_links(&root).await?,
                [
                    "/redfish/v1/Chassis/1",
                    "/redfish/v1/Chassis/2",
                    "/redfish/v1/Chassis/3"
                ],
                "{}",
                next_link
            );
        }
    }
    let contacted = elsewhere
        .received_requests()
        .await
        .ok_or("recorded requests")?;
    assert!(contacted.is_empty());
    Ok(())
}
