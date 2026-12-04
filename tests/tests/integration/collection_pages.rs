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

//! Collections a service splits into pages linked with
//! `Members@odata.nextLink`: the wrappers read every page, each one on its
//! own and repaired like any other document, and reject next links that
//! leave the BMC or loop.

use std::collections::HashMap;
use std::error::Error as StdError;
use std::sync::Arc;
use std::sync::Mutex;

use nv_redfish::error::NextLinkRejection;
use nv_redfish::Error;
use nv_redfish::ServiceRoot;
use nv_redfish_bmc_mock::Error as MockError;
use nv_redfish_core::query::ExpandQuery;
use nv_redfish_core::repair::decode;
use nv_redfish_core::repair::decode_raw;
use nv_redfish_core::Action;
use nv_redfish_core::BoxTryStream;
use nv_redfish_core::EntityTypeRef;
use nv_redfish_core::Expandable;
use nv_redfish_core::FilterQuery;
use nv_redfish_core::HttpPushUriUpdateRequest;
use nv_redfish_core::ModificationResponse;
use nv_redfish_core::MultipartUpdateRequest;
use nv_redfish_core::ODataETag;
use nv_redfish_core::ODataId;
use nv_redfish_core::Raw;
use nv_redfish_core::Repair;
use nv_redfish_core::RepairError;
use nv_redfish_core::SessionCreateResponse;
use nv_redfish_core::UploadReader;
use nv_redfish_quirks::Match;
use nv_redfish_quirks::RulesBmc;
use nv_redfish_quirks::UserRule;
use nv_redfish_tests::anonymous_1_9_service_root;
use nv_redfish_tests::json_merge;
use nv_redfish_tests::Bmc;
use nv_redfish_tests::Expect;
use nv_redfish_tests::ODATA_ID;
use nv_redfish_tests::ODATA_TYPE;
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;
use serde_json::Value;
use tokio::test;
use url::Url;

const CHASSIS: &str = "/redfish/v1/Chassis";
const UPDATE_SERVICE: &str = "/redfish/v1/UpdateService";
const INVENTORY: &str = "/redfish/v1/UpdateService/FirmwareInventory";
const NEXT_LINK: &str = "Members@odata.nextLink";

fn link(id: &str) -> Value {
    json!({ ODATA_ID: format!("{CHASSIS}/{id}") })
}

fn chassis(id: &str) -> Value {
    json!({
        ODATA_ID: format!("{CHASSIS}/{id}"),
        ODATA_TYPE: "#Chassis.v1_23_0.Chassis",
        "Id": id,
        "Name": format!("Chassis {id}"),
        "ChassisType": "RackMount",
    })
}

/// A page of the chassis collection listing `members`, or no `Members` at
/// all for `None`, and linking to `next_link`.
fn page(members: Option<Value>, next_link: Option<&str>) -> Value {
    let mut page = json!({
        ODATA_ID: CHASSIS,
        ODATA_TYPE: "#ChassisCollection.ChassisCollection",
        "Name": "Chassis Collection",
    });
    if let Some(members) = members {
        page["Members"] = members;
    }
    if let Some(next_link) = next_link {
        page[NEXT_LINK] = json!(next_link);
    }
    page
}

fn chassis_ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| format!("{CHASSIS}/{id}")).collect()
}

/// A root that links the chassis, merged with `fields`.
async fn root(bmc: &Arc<Bmc>, fields: Value) -> Result<ServiceRoot<Bmc>, Box<dyn StdError>> {
    let root_id = ODataId::service_root();
    let fields = json_merge([&json!({ "Chassis": { ODATA_ID: CHASSIS } }), &fields]);
    bmc.expect(Expect::get(
        &root_id,
        anonymous_1_9_service_root(&root_id, fields),
    ));
    Ok(ServiceRoot::new(bmc.clone()).await?)
}

async fn chassis_links<B: nv_redfish::Bmc>(root: &ServiceRoot<B>) -> Result<Vec<String>, Error<B>> {
    Ok(root
        .chassis_links()
        .await?
        .unwrap_or_default()
        .iter()
        .map(|link| link.odata_id().to_string())
        .collect())
}

#[test]
async fn chassis_links_and_members_cover_every_page() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let root = root(&bmc, json!({})).await?;
    let expect_pages = || {
        bmc.expect(Expect::get(
            CHASSIS,
            page(
                Some(json!([link("1"), link("2")])),
                Some("/redfish/v1/Chassis?$skip=2"),
            ),
        ));
        bmc.expect(Expect::get(
            format!("{CHASSIS}?$skip=2"),
            page(Some(json!([link("3")])), None),
        ));
    };

    expect_pages();
    assert_eq!(chassis_links(&root).await?, chassis_ids(&["1", "2", "3"]));

    expect_pages();
    let collection = root.chassis().await?.ok_or("chassis")?;
    for id in ["1", "2", "3"] {
        bmc.expect(Expect::get(format!("{CHASSIS}/{id}"), chassis(id)));
    }
    let members: Vec<_> = collection
        .members()
        .await?
        .iter()
        .map(|chassis| chassis.raw().odata_id.to_string())
        .collect();
    assert_eq!(members, chassis_ids(&["1", "2", "3"]));
    Ok(())
}

#[test]
async fn a_next_link_resolves_against_the_page_that_holds_it() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let root = root(&bmc, json!({})).await?;
    // A query, a relative path, and a path with dot segments and a fragment.
    for (page_id, member, next_link) in [
        (CHASSIS, "1", "?$skip=1"),
        ("/redfish/v1/Chassis?$skip=1", "2", "Chassis?$skip=2"),
        (
            "/redfish/v1/Chassis?$skip=2",
            "3",
            "../v1/./Chassis?$skip=3#page",
        ),
    ] {
        bmc.expect(Expect::get(
            page_id,
            page(Some(json!([link(member)])), Some(next_link)),
        ));
    }
    bmc.expect(Expect::get(
        format!("{CHASSIS}?$skip=3"),
        page(Some(json!([link("4")])), None),
    ));

    assert_eq!(
        chassis_links(&root).await?,
        chassis_ids(&["1", "2", "3", "4"])
    );
    Ok(())
}

#[test]
async fn a_paged_collection_keeps_each_member_once_at_its_first_listing(
) -> Result<(), Box<dyn StdError>> {
    // Paging over a collection that changes between pages can list a
    // member twice, on any page.
    let bmc = Arc::new(Bmc::default());
    let root = root(&bmc, json!({})).await?;
    bmc.expect(Expect::get(
        CHASSIS,
        page(
            Some(json!([link("1"), link("1"), link("2")])),
            Some("?$skip=3"),
        ),
    ));
    bmc.expect(Expect::get(
        format!("{CHASSIS}?$skip=3"),
        page(Some(json!([link("2"), link("3"), link("3")])), None),
    ));
    assert_eq!(chassis_links(&root).await?, chassis_ids(&["1", "2", "3"]));

    // A collection in one page is read as the service lists it.
    bmc.expect(Expect::get(
        CHASSIS,
        page(Some(json!([link("1"), link("1")])), None),
    ));
    assert_eq!(chassis_links(&root).await?, chassis_ids(&["1", "1"]));
    Ok(())
}

#[test]
async fn a_next_link_resolves_against_the_uri_its_page_was_requested_with(
) -> Result<(), Box<dyn StdError>> {
    // A page whose `@odata.id` names another collection, as after a
    // redirect, still resolves against the URI it was requested with.
    let bmc = Arc::new(Bmc::default());
    let root = root(&bmc, json!({})).await?;
    let mut moved = page(Some(json!([link("1")])), Some("?$skip=1"));
    moved[ODATA_ID] = json!("/redfish/v1/Inventory/Chassis");
    bmc.expect(Expect::get(CHASSIS, moved));
    bmc.expect(Expect::get(
        format!("{CHASSIS}?$skip=1"),
        page(Some(json!([link("2")])), None),
    ));
    assert_eq!(chassis_links(&root).await?, chassis_ids(&["1", "2"]));

    // Pages under their own paths, each naming the collection as its
    // `@odata.id`.
    bmc.expect(Expect::get(
        CHASSIS,
        page(
            Some(json!([link("1")])),
            Some("/redfish/v1/Chassis/pages/2"),
        ),
    ));
    bmc.expect(Expect::get(
        "/redfish/v1/Chassis/pages/2",
        page(Some(json!([link("2")])), Some("3")),
    ));
    bmc.expect(Expect::get(
        "/redfish/v1/Chassis/pages/3",
        page(Some(json!([link("3")])), None),
    ));
    assert_eq!(chassis_links(&root).await?, chassis_ids(&["1", "2", "3"]));
    Ok(())
}

#[test]
async fn distinct_continuation_tokens_are_distinct_pages() -> Result<(), Box<dyn StdError>> {
    // An encoded `&` and `=` are part of the token; the plain ones are not.
    let bmc = Arc::new(Bmc::default());
    let root = root(&bmc, json!({})).await?;
    bmc.expect(Expect::get(
        CHASSIS,
        page(Some(json!([link("1")])), Some("?$skiptoken=a%26b%3D2")),
    ));
    bmc.expect(Expect::get(
        format!("{CHASSIS}?$skiptoken=a%26b%3D2"),
        page(Some(json!([link("2")])), Some("?$skiptoken=a&b=2")),
    ));
    bmc.expect(Expect::get(
        format!("{CHASSIS}?$skiptoken=a&b=2"),
        page(Some(json!([link("3")])), None),
    ));

    assert_eq!(chassis_links(&root).await?, chassis_ids(&["1", "2", "3"]));
    Ok(())
}

#[test]
async fn an_inline_collection_that_links_to_more_pages_is_read_whole(
) -> Result<(), Box<dyn StdError>> {
    // The root holds the first page of the chassis; the collection is read
    // again by its `@odata.id`, every page of it.
    let bmc = Arc::new(Bmc::default());
    let inline = page(Some(json!([link("1")])), Some("?$skip=1"));
    let root = root(&bmc, json!({ "Chassis": inline })).await?;
    bmc.expect(Expect::get(
        CHASSIS,
        page(Some(json!([link("1")])), Some("?$skip=1")),
    ));
    bmc.expect(Expect::get(
        format!("{CHASSIS}?$skip=1"),
        page(Some(json!([link("2")])), None),
    ));

    assert_eq!(chassis_links(&root).await?, chassis_ids(&["1", "2"]));
    Ok(())
}

#[test]
async fn an_inline_collection_with_every_member_takes_no_request() -> Result<(), Box<dyn StdError>>
{
    // The mock expects no request, so one would fail the read.
    let bmc = Arc::new(Bmc::default());
    let inline = page(Some(json!([link("1"), link("2")])), None);
    let root = root(&bmc, json!({ "Chassis": inline })).await?;

    assert_eq!(chassis_links(&root).await?, chassis_ids(&["1", "2"]));
    Ok(())
}

#[test]
async fn pages_that_list_no_members_keep_the_members_of_the_others() -> Result<(), Box<dyn StdError>>
{
    // Every page but one lists no members: one kind of page has a null
    // `Members`, the other none. The first and second pages are one kind,
    // the last page the other.
    for (one, other) in [(Some(Value::Null), None), (None, Some(Value::Null))] {
        let bmc = Arc::new(Bmc::default());
        let root = root(&bmc, json!({})).await?;
        bmc.expect(Expect::get(CHASSIS, page(one.clone(), Some("?$skip=1"))));
        bmc.expect(Expect::get(
            format!("{CHASSIS}?$skip=1"),
            page(one, Some("?$skip=2")),
        ));
        bmc.expect(Expect::get(
            format!("{CHASSIS}?$skip=2"),
            page(Some(json!([link("2")])), Some("?$skip=3")),
        ));
        bmc.expect(Expect::get(format!("{CHASSIS}?$skip=3"), page(other, None)));

        assert_eq!(chassis_links(&root).await?, chassis_ids(&["2"]));
    }
    Ok(())
}

#[test]
async fn an_expanded_first_page_keeps_its_members_and_gains_the_linked_ones(
) -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let root = root(
        &bmc,
        json!({ "ProtocolFeaturesSupported": { "ExpandQuery": { "NoLinks": true } } }),
    )
    .await?;
    // The first page is expanded; the page its link names is read as the
    // link says, here with links only. It lists the first chassis again,
    // which keeps its expanded listing: the mock expects no read of it.
    bmc.expect(Expect::expand(
        CHASSIS,
        page(Some(json!([chassis("1"), chassis("2")])), Some("?$skip=2")),
    ));
    bmc.expect(Expect::get(
        format!("{CHASSIS}?$skip=2"),
        page(Some(json!([link("1"), link("3")])), None),
    ));
    let collection = root.chassis().await?.ok_or("chassis")?;

    // Only the member the later page links needs a read of its own.
    bmc.expect(Expect::get(format!("{CHASSIS}/3"), chassis("3")));
    let names: Vec<_> = collection
        .members()
        .await?
        .iter()
        .map(|chassis| chassis.raw().name.to_string())
        .collect();
    assert_eq!(names, ["Chassis 1", "Chassis 2", "Chassis 3"]);
    Ok(())
}

#[test]
async fn an_expand_answered_with_a_reference_reads_every_page() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let root = root(
        &bmc,
        json!({ "ProtocolFeaturesSupported": { "ExpandQuery": { "NoLinks": true } } }),
    )
    .await?;
    bmc.expect(Expect::expand(CHASSIS, json!({ ODATA_ID: CHASSIS })));
    bmc.expect(Expect::get(
        CHASSIS,
        page(Some(json!([link("1")])), Some("?$skip=1")),
    ));
    bmc.expect(Expect::get(
        format!("{CHASSIS}?$skip=1"),
        page(Some(json!([link("2")])), None),
    ));
    let collection = root.chassis().await?.ok_or("chassis")?;

    for id in ["1", "2"] {
        bmc.expect(Expect::get(format!("{CHASSIS}/{id}"), chassis(id)));
    }
    let members: Vec<_> = collection
        .members()
        .await?
        .iter()
        .map(|chassis| chassis.raw().odata_id.to_string())
        .collect();
    assert_eq!(members, chassis_ids(&["1", "2"]));
    Ok(())
}

#[test]
async fn a_next_link_back_to_the_first_request_is_not_followed() -> Result<(), Box<dyn StdError>> {
    // The first page was read with `$expand=.`; its link names that read
    // again. The mock expects no request to it, so one would fail with
    // another error.
    let bmc = Arc::new(Bmc::default());
    let root = root(
        &bmc,
        json!({ "ProtocolFeaturesSupported": { "ExpandQuery": { "NoLinks": true } } }),
    )
    .await?;
    bmc.expect(Expect::expand(
        CHASSIS,
        page(Some(json!([chassis("1")])), Some("?$expand=.")),
    ));

    assert_eq!(
        rejection(root.chassis().await)?,
        NextLinkRejection::RepeatsPage
    );
    Ok(())
}

/// A firmware component dated the way iDRAC dates most of them, which
/// does not deserialize without a repair.
fn undated_firmware(id: &str) -> Value {
    json!({
        ODATA_ID: format!("{INVENTORY}/{id}"),
        ODATA_TYPE: "#SoftwareInventory.v1_4_0.SoftwareInventory",
        "Id": id,
        "Name": id,
        "Version": "1.0",
        "ReleaseDate": "00:00:00Z",
    })
}

/// A root of `vendor` with an update service, expanding collections.
fn root_with_update_service(vendor: &str) -> Value {
    let root_id = ODataId::service_root();
    anonymous_1_9_service_root(
        &root_id,
        json!({
            "Vendor": vendor,
            "UpdateService": { ODATA_ID: UPDATE_SERVICE },
            "ProtocolFeaturesSupported": { "ExpandQuery": { "NoLinks": true } },
        }),
    )
}

/// The update service and its firmware inventory, split into two pages
/// that each list one undated component inline.
fn expect_paged_inventory(bmc: &Bmc) {
    bmc.expect(Expect::get(
        UPDATE_SERVICE,
        json!({
            ODATA_ID: UPDATE_SERVICE,
            ODATA_TYPE: "#UpdateService.v1_9_0.UpdateService",
            "Id": "UpdateService",
            "Name": "Update Service",
            "FirmwareInventory": { ODATA_ID: INVENTORY },
        }),
    ));
    let inventory_page = |firmware: &str, next_link: Option<&str>| {
        let mut page = json!({
            ODATA_ID: INVENTORY,
            ODATA_TYPE: "#SoftwareInventoryCollection.SoftwareInventoryCollection",
            "Name": "Firmware Inventory",
            "Members": [undated_firmware(firmware)],
        });
        if let Some(next_link) = next_link {
            page[NEXT_LINK] = json!(next_link);
        }
        page
    };
    bmc.expect(Expect::expand(
        INVENTORY,
        inventory_page("BMC", Some("?$skip=1")),
    ));
    bmc.expect(Expect::get(
        format!("{INVENTORY}?$skip=1"),
        inventory_page("BIOS", None),
    ));
}

/// The names of the firmware components, every one of them repaired.
async fn repaired_firmware<B: nv_redfish::Bmc + 'static>(
    root: &ServiceRoot<B>,
) -> Result<Vec<String>, Box<dyn StdError>> {
    let inventories = root
        .update_service()
        .await?
        .ok_or("update service")?
        .firmware_inventories()
        .await?
        .ok_or("firmware inventory")?;
    assert!(inventories
        .iter()
        .all(|inventory| inventory.raw().release_date.is_none()));
    Ok(inventories
        .iter()
        .map(|inventory| inventory.raw().name.to_string())
        .collect())
}

#[test]
async fn the_platforms_repairs_apply_to_every_page() -> Result<(), Box<dyn StdError>> {
    // Dell's firmware release date repair.
    let bmc = Arc::new(Bmc::default());
    bmc.expect(Expect::get(
        ODataId::service_root(),
        root_with_update_service("Dell"),
    ));
    let root = ServiceRoot::new(bmc.clone()).await?;
    expect_paged_inventory(&bmc);

    assert_eq!(repaired_firmware(&root).await?, ["BMC", "BIOS"]);
    Ok(())
}

#[test]
async fn the_callers_rules_apply_to_every_page() -> Result<(), Box<dyn StdError>> {
    // HPE has no release date repair; the caller's rule drops the date.
    let undate = UserRule::new(
        "undate",
        Match::Type("SoftwareInventory".into()),
        |mut v| {
            if let Some(document) = v.as_object_mut() {
                document.remove("ReleaseDate");
            }
            v
        },
    );
    let bmc = Arc::new(RulesBmc::new(Bmc::default(), vec![undate]));
    bmc.inner().expect(Expect::get(
        ODataId::service_root(),
        root_with_update_service("HPE"),
    ));
    let root = ServiceRoot::new(bmc.clone()).await?;
    expect_paged_inventory(bmc.inner());

    assert_eq!(repaired_firmware(&root).await?, ["BMC", "BIOS"]);
    Ok(())
}

#[test]
async fn a_collection_with_nullable_members_reads_every_page() -> Result<(), Box<dyn StdError>> {
    // BlueField DPUs send `Members` as null, which the wrappers read as a
    // collection of their own.
    let bmc = Arc::new(Bmc::default());
    let root = root(
        &bmc,
        json!({ "Vendor": "Nvidia", "Product": "BlueField-3 DPU" }),
    )
    .await?;
    bmc.expect(Expect::get(
        CHASSIS,
        page(Some(Value::Null), Some("?$skip=1")),
    ));
    bmc.expect(Expect::get(
        format!("{CHASSIS}?$skip=1"),
        page(Some(json!([link("Card1")])), None),
    ));
    let collection = root.chassis().await?.ok_or("chassis")?;

    bmc.expect(Expect::get(format!("{CHASSIS}/Card1"), chassis("Card1")));
    let members: Vec<_> = collection
        .members()
        .await?
        .iter()
        .map(|chassis| chassis.raw().odata_id.to_string())
        .collect();
    assert_eq!(members, chassis_ids(&["Card1"]));
    Ok(())
}

/// Why a read did not follow a next link.
fn rejection<T, B: nv_redfish::Bmc>(
    read: Result<T, Error<B>>,
) -> Result<NextLinkRejection, Box<dyn StdError>> {
    match read {
        Err(Error::NextLinkRejected { reason, .. }) => Ok(reason),
        Err(error) => Err(format!("expected a rejected next link, got {error}").into()),
        Ok(_) => Err("expected a rejected next link, the read succeeded".into()),
    }
}

#[test]
async fn a_next_link_with_an_unencoded_space_is_read_with_it_encoded(
) -> Result<(), Box<dyn StdError>> {
    // Some services leave the spaces of a `$filter` unencoded in the next
    // link of a log. The page is read with each space as `%20`; the mock
    // expects exactly that id.
    let managers = "/redfish/v1/Managers";
    let manager = "/redfish/v1/Managers/1";
    let log_services = "/redfish/v1/Managers/1/LogServices";
    let log = "/redfish/v1/Managers/1/LogServices/Log";
    let entries = "/redfish/v1/Managers/1/LogServices/Log/Entries";
    let bmc = Arc::new(Bmc::default());
    let root_id = ODataId::service_root();
    bmc.expect(Expect::get(
        &root_id,
        anonymous_1_9_service_root(&root_id, json!({ "Managers": { ODATA_ID: managers } })),
    ));
    let root = ServiceRoot::new(bmc.clone()).await?;
    bmc.expect(Expect::get(
        managers,
        json!({
            ODATA_ID: managers,
            ODATA_TYPE: "#ManagerCollection.ManagerCollection",
            "Name": "Manager Collection",
            "Members": [{
                ODATA_ID: manager,
                ODATA_TYPE: "#Manager.v1_16_0.Manager",
                "Id": "1",
                "Name": "Manager",
                "LogServices": {
                    ODATA_ID: log_services,
                    ODATA_TYPE: "#LogServiceCollection.LogServiceCollection",
                    "Name": "Log Services",
                    "Members": [{
                        ODATA_ID: log,
                        ODATA_TYPE: "#LogService.v1_0_0.LogService",
                        "Id": "Log",
                        "Name": "Log",
                        "Entries": { ODATA_ID: entries },
                    }],
                },
            }],
        }),
    ));
    let manager = root
        .managers()
        .await?
        .ok_or("managers")?
        .members()
        .await?
        .pop()
        .ok_or("manager")?;
    let log = manager
        .log_services()
        .await?
        .ok_or("log services")?
        .pop()
        .ok_or("log")?;
    let entries_page = |id: &str, next_link: Option<&str>| {
        let mut page = json!({
            ODATA_ID: entries,
            ODATA_TYPE: "#LogEntryCollection.LogEntryCollection",
            "Name": "Log Entries",
            "Members": [{
                ODATA_ID: format!("{entries}/{id}"),
                ODATA_TYPE: "#LogEntry.v1_0_0.LogEntry",
                "Id": id,
                "Name": "Log Entry",
                "EntryType": "Event",
            }],
        });
        if let Some(next_link) = next_link {
            page[NEXT_LINK] = json!(next_link);
        }
        page
    };
    bmc.expect(Expect::get(
        entries,
        entries_page("1", Some(&format!("{entries}?$filter=Created gt 2026"))),
    ));
    bmc.expect(Expect::get(
        format!("{entries}?$filter=Created%20gt%202026"),
        entries_page("2", None),
    ));

    let read: Vec<_> = log
        .entries()
        .await?
        .ok_or("entries")?
        .iter()
        .map(|entry| entry.id.to_string())
        .collect();
    assert_eq!(read, ["1", "2"]);
    Ok(())
}

#[test]
async fn a_next_link_with_a_host_is_read_from_the_bmc_by_its_path() -> Result<(), Box<dyn StdError>>
{
    // A full URL and a network-path reference, as a service that names its
    // own address sends them.
    for next_link in [
        "https://bmc.example/redfish/v1/Chassis?$skip=1",
        "//bmc.example/redfish/v1/Chassis?$skip=1",
    ] {
        let bmc = Arc::new(Bmc::default());
        let root = root(&bmc, json!({})).await?;
        bmc.expect(Expect::get(
            CHASSIS,
            page(Some(json!([link("1")])), Some(next_link)),
        ));
        bmc.expect(Expect::get(
            format!("{CHASSIS}?$skip=1"),
            page(Some(json!([link("2")])), None),
        ));

        assert_eq!(chassis_links(&root).await?, chassis_ids(&["1", "2"]));
    }
    Ok(())
}

#[test]
async fn a_next_link_that_names_no_path_is_not_followed() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let root = root(&bmc, json!({})).await?;
    bmc.expect(Expect::get(
        CHASSIS,
        page(Some(json!([link("1")])), Some("urn:redfish:Chassis:2")),
    ));

    assert_eq!(
        rejection(chassis_links(&root).await)?,
        NextLinkRejection::NotAPath
    );
    Ok(())
}

#[test]
async fn a_malformed_page_fails_the_read() -> Result<(), Box<dyn StdError>> {
    // `Members` that are not a list, and a page that is not an object.
    for later in [page(Some(json!({})), None), json!([])] {
        let bmc = Arc::new(Bmc::default());
        let root = root(&bmc, json!({})).await?;
        bmc.expect(Expect::get(
            CHASSIS,
            page(Some(json!([link("1")])), Some("?$skip=1")),
        ));
        bmc.expect(Expect::get(format!("{CHASSIS}?$skip=1"), later));

        assert!(matches!(chassis_links(&root).await, Err(Error::Decode(_))));
    }
    Ok(())
}

#[test]
async fn a_next_link_to_a_page_of_another_type_is_not_followed() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let root = root(&bmc, json!({})).await?;
    bmc.expect(Expect::get(
        CHASSIS,
        page(Some(json!([link("1")])), Some("?$skip=1")),
    ));
    bmc.expect(Expect::get(
        format!("{CHASSIS}?$skip=1"),
        json!({
            ODATA_ID: "/redfish/v1/Managers",
            ODATA_TYPE: "#ManagerCollection.ManagerCollection",
            "Name": "Manager Collection",
            "Members": [{ ODATA_ID: "/redfish/v1/Managers/1" }],
        }),
    ));
    assert_eq!(
        rejection(chassis_links(&root).await)?,
        NextLinkRejection::OtherType
    );

    // A type that differs only in its version is the same type.
    let mut versioned = page(Some(json!([link("2")])), None);
    versioned[ODATA_TYPE] = json!("#ChassisCollection.v1_0_0.ChassisCollection");
    bmc.expect(Expect::get(
        CHASSIS,
        page(Some(json!([link("1")])), Some("?$skip=1")),
    ));
    bmc.expect(Expect::get(format!("{CHASSIS}?$skip=1"), versioned));
    assert_eq!(chassis_links(&root).await?, chassis_ids(&["1", "2"]));
    Ok(())
}

#[test]
async fn a_next_link_that_is_not_a_string_fails_the_read() -> Result<(), Box<dyn StdError>> {
    // On a collection held inline, which the mock expects no request for.
    let bmc = Arc::new(Bmc::default());
    let mut inline = page(Some(json!([link("1")])), None);
    inline[NEXT_LINK] = json!(50);
    let inline_root = root(&bmc, json!({ "Chassis": inline })).await?;
    assert!(matches!(
        chassis_links(&inline_root).await,
        Err(Error::Decode(_))
    ));

    // On the first page or a later one.
    let bmc = Arc::new(Bmc::default());
    let root = root(&bmc, json!({})).await?;
    let mut first = page(Some(json!([link("1")])), None);
    first[NEXT_LINK] = json!(50);
    bmc.expect(Expect::get(CHASSIS, first));
    assert!(matches!(chassis_links(&root).await, Err(Error::Decode(_))));

    let mut later = page(Some(json!([link("2")])), None);
    later[NEXT_LINK] = json!(50);
    bmc.expect(Expect::get(
        CHASSIS,
        page(Some(json!([link("1")])), Some("?$skip=1")),
    ));
    bmc.expect(Expect::get(format!("{CHASSIS}?$skip=1"), later));
    assert!(matches!(chassis_links(&root).await, Err(Error::Decode(_))));
    Ok(())
}

#[test]
async fn a_next_link_that_repeats_a_page_is_not_followed() -> Result<(), Box<dyn StdError>> {
    // Back to the first page, or to the page itself under another fragment.
    for repeated in ["/redfish/v1/Chassis", "?$skip=1#again"] {
        let bmc = Arc::new(Bmc::default());
        let root = root(&bmc, json!({})).await?;
        bmc.expect(Expect::get(
            CHASSIS,
            page(Some(json!([link("1")])), Some("?$skip=1")),
        ));
        bmc.expect(Expect::get(
            format!("{CHASSIS}?$skip=1"),
            page(Some(json!([link("2")])), Some(repeated)),
        ));

        assert_eq!(
            rejection(chassis_links(&root).await)?,
            NextLinkRejection::RepeatsPage
        );
    }
    Ok(())
}

#[test]
async fn an_empty_or_null_next_link_ends_the_collection() -> Result<(), Box<dyn StdError>> {
    for end in [json!(""), Value::Null] {
        let bmc = Arc::new(Bmc::default());
        let root = root(&bmc, json!({})).await?;
        let mut last = page(Some(json!([link("2")])), None);
        last[NEXT_LINK] = end;
        bmc.expect(Expect::get(
            CHASSIS,
            page(Some(json!([link("1")])), Some("?$skip=1")),
        ));
        bmc.expect(Expect::get(format!("{CHASSIS}?$skip=1"), last));

        assert_eq!(chassis_links(&root).await?, chassis_ids(&["1", "2"]));
    }
    Ok(())
}

#[test]
async fn a_rejected_next_link_hides_its_query_values() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let root = root(&bmc, json!({})).await?;
    let next_link = "?$skiptoken=opaque-value";
    bmc.expect(Expect::get(
        CHASSIS,
        page(Some(json!([link("1")])), Some(next_link)),
    ));
    bmc.expect(Expect::get(
        format!("{CHASSIS}{next_link}"),
        page(Some(json!([link("2")])), Some(next_link)),
    ));

    let error = chassis_links(&root)
        .await
        .err()
        .ok_or("the repeated page is rejected")?;
    for shown in [format!("{error}"), format!("{error:?}")] {
        assert!(!shown.contains("opaque-value"), "{}", shown);
        assert!(shown.contains("/redfish/v1/Chassis"), "{}", shown);
    }
    Ok(())
}

/// A transport that resolves every id against its base URL with
/// `Url::join`, as a custom transport may, and records the URLs it reads.
struct JoiningBmc {
    base: Url,
    pages: HashMap<String, Value>,
    read: Mutex<Vec<Url>>,
}

impl JoiningBmc {
    fn read(&self) -> Vec<Url> {
        self.read
            .lock()
            .map(|read| read.clone())
            .unwrap_or_default()
    }
}

impl nv_redfish_core::Bmc for JoiningBmc {
    type Error = MockError;

    async fn expand<T: Expandable>(
        &self,
        id: &ODataId,
        _query: ExpandQuery,
    ) -> Result<Arc<T>, Self::Error> {
        self.get(id).await
    }

    async fn get<T: EntityTypeRef + for<'de> Deserialize<'de> + 'static>(
        &self,
        id: &ODataId,
    ) -> Result<Arc<T>, Self::Error> {
        let url = self
            .base
            .join(&id.to_string())
            .map_err(|_| MockError::NotSupported)?;
        if let Ok(mut read) = self.read.lock() {
            read.push(url.clone());
        }
        let page = self
            .pages
            .get(url.as_str())
            .cloned()
            .ok_or(MockError::HttpStatus(404))?;
        decode(page)
            .map(Arc::new)
            .map_err(MockError::BadResponseJson)
    }

    async fn filter<T: EntityTypeRef + for<'de> Deserialize<'de> + 'static>(
        &self,
        id: &ODataId,
        _query: FilterQuery,
    ) -> Result<Arc<T>, Self::Error> {
        self.get(id).await
    }

    async fn get_repaired<T: EntityTypeRef + for<'de> Deserialize<'de> + 'static>(
        &self,
        id: &ODataId,
        repair: &impl Repair,
    ) -> Result<Arc<T>, RepairError<Self::Error>> {
        decode_raw(self.get::<Raw>(id).await, repair)
    }

    async fn expand_repaired<T: Expandable>(
        &self,
        id: &ODataId,
        query: ExpandQuery,
        repair: &impl Repair,
    ) -> Result<Arc<T>, RepairError<Self::Error>> {
        decode_raw(self.expand::<Raw>(id, query).await, repair)
    }

    async fn filter_repaired<T: EntityTypeRef + for<'de> Deserialize<'de> + 'static>(
        &self,
        id: &ODataId,
        query: FilterQuery,
        repair: &impl Repair,
    ) -> Result<Arc<T>, RepairError<Self::Error>> {
        decode_raw(self.filter::<Raw>(id, query).await, repair)
    }

    async fn create<V: Send + Sync + Serialize, R: Send + Sync + for<'de> Deserialize<'de>>(
        &self,
        _id: &ODataId,
        _query: &V,
    ) -> Result<ModificationResponse<R>, Self::Error> {
        Err(MockError::NotSupported)
    }

    async fn create_session<
        V: Send + Sync + Serialize,
        R: Send + Sync + for<'de> Deserialize<'de>,
    >(
        &self,
        _id: &ODataId,
        _query: &V,
    ) -> Result<SessionCreateResponse<R>, Self::Error> {
        Err(MockError::NotSupported)
    }

    async fn update<V: Sync + Send + Serialize, R: Send + Sync + for<'de> Deserialize<'de>>(
        &self,
        _id: &ODataId,
        _etag: Option<&ODataETag>,
        _update: &V,
    ) -> Result<ModificationResponse<R>, Self::Error> {
        Err(MockError::NotSupported)
    }

    async fn delete<R: EntityTypeRef + for<'de> Deserialize<'de>>(
        &self,
        _id: &ODataId,
    ) -> Result<ModificationResponse<R>, Self::Error> {
        Err(MockError::NotSupported)
    }

    async fn action<T: Send + Sync + Serialize, R: Send + Sync + for<'de> Deserialize<'de>>(
        &self,
        _action: &Action<T, R>,
        _params: &T,
    ) -> Result<ModificationResponse<R>, Self::Error> {
        Err(MockError::NotSupported)
    }

    async fn poll<R: Send + Sync + for<'de> Deserialize<'de>>(
        &self,
        _uri: &ODataId,
    ) -> Result<ModificationResponse<R>, Self::Error> {
        Err(MockError::NotSupported)
    }

    async fn multipart_update<U, V, R>(
        &self,
        _uri: &str,
        _request: MultipartUpdateRequest<'_, U, V>,
    ) -> Result<ModificationResponse<R>, Self::Error>
    where
        U: UploadReader,
        R: Send + Sync + for<'de> Deserialize<'de>,
        V: Send + Sync + Serialize,
    {
        Err(MockError::NotSupported)
    }

    async fn http_push_uri_update<U, R>(
        &self,
        _uri: &str,
        _request: HttpPushUriUpdateRequest<U>,
    ) -> Result<ModificationResponse<R>, Self::Error>
    where
        U: UploadReader,
        R: Send + Sync + for<'de> Deserialize<'de>,
    {
        Err(MockError::NotSupported)
    }

    async fn stream<T: Sized + for<'de> Deserialize<'de> + Send + 'static>(
        &self,
        _uri: &str,
    ) -> Result<BoxTryStream<T, Self::Error>, Self::Error> {
        Err(MockError::NotSupported)
    }
}

#[test]
async fn a_next_link_that_url_join_reads_from_another_host_is_not_followed(
) -> Result<(), Box<dyn StdError>> {
    // Read by its path, the first link is `//other.example/redfish/v1/Chassis`;
    // `Url::join` reads the backslash of the second as a `/`. Either would
    // be read from another host.
    for next_link in [
        "https://bmc.example//other.example/redfish/v1/Chassis",
        "/\\other.example/redfish/v1/Chassis",
    ] {
        let root_id = ODataId::service_root();
        let pages = [
            (
                "https://bmc.example/redfish/v1",
                anonymous_1_9_service_root(&root_id, json!({ "Chassis": { ODATA_ID: CHASSIS } })),
            ),
            (
                "https://bmc.example/redfish/v1/Chassis",
                page(Some(json!([link("1")])), Some(next_link)),
            ),
            (
                "https://other.example/redfish/v1/Chassis",
                page(Some(json!([link("elsewhere")])), None),
            ),
        ];
        let bmc = Arc::new(JoiningBmc {
            base: Url::parse("https://bmc.example/")?,
            pages: pages
                .iter()
                .map(|(url, page)| ((*url).to_owned(), page.clone()))
                .collect(),
            read: Mutex::default(),
        });
        let root = ServiceRoot::new(bmc.clone()).await?;

        let rejected = rejection(chassis_links(&root).await);

        let read = bmc.read();
        assert!(
            read.iter().all(|url| url.host_str() == Some("bmc.example")),
            "{}: {:?}",
            next_link,
            read
        );
        assert_eq!(rejected?, NextLinkRejection::NotAPath, "{}", next_link);
    }
    Ok(())
}
