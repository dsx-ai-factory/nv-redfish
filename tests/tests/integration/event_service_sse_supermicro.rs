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
//! Integration tests for SSE event records whose `EventTimestamp` has no
//! offset.
//!
//! `EventTimestamp` is an `Edm.DateTimeOffset`, which requires an offset, so
//! such a record fails to deserialize. `BmcQuirks` selects a patch that adds
//! `Z` for the Supermicro firmware that sends them.

use futures_util::StreamExt as _;
use nv_redfish::event_service::EventStreamPayload;
use nv_redfish::ServiceRoot;
use nv_redfish_core::ODataId;
use nv_redfish_tests::Bmc;
use nv_redfish_tests::Expect;
use nv_redfish_tests::ODATA_ID;
use nv_redfish_tests::ODATA_TYPE;
use serde_json::json;
use serde_json::Value;
use std::error::Error as StdError;
use std::sync::Arc;
use tokio::test;

const SERVICE_ROOT_DATA_TYPE: &str = "#ServiceRoot.v1_13_0.ServiceRoot";
const EVENT_SERVICE_DATA_TYPE: &str = "#EventService.v1_9_3.EventService";
const EVENT_DATA_TYPE: &str = "#Event.v1_0_9.Event";
const EVENT_SERVICE_ID: &str = "/redfish/v1/EventService";
const SSE_URI: &str = "/redfish/v1/EventService/SSE";
const EVENT_ID: &str = "678";

/// Supermicro's own BMC firmware stamps SSE event records without an offset.
#[test]
async fn supermicro_sse_record_without_timestamp_offset_is_supported(
) -> Result<(), Box<dyn StdError>> {
    let (bmc, payload) = first_stream_payload("Supermicro").await?;

    let Ok(EventStreamPayload::Event(event)) = &payload else {
        panic!(
            "Supermicro event record must deserialize, got {:?}",
            payload
        );
    };
    let record = event.events[0].get(bmc.as_ref()).await?;
    let timestamp = record
        .event_timestamp
        .as_ref()
        .expect("record keeps its timestamp");
    assert_eq!(timestamp.to_string(), "2026-12-14T07:01:24Z");

    Ok(())
}

/// The control: the same record fails on its timestamp when no quirk is
/// selected.
#[test]
async fn unclassified_vendor_drops_the_same_record() -> Result<(), Box<dyn StdError>> {
    let (_, payload) = first_stream_payload("ACME").await?;

    let error = payload.expect_err("record must fail when the vendor selects no patches");
    let error = format!("{error:?}");
    assert!(
        error.contains("offset hour"),
        "must fail on the missing offset, not something incidental: {}",
        error
    );

    Ok(())
}

/// Returns the stream's first item still wrapped: the error case is a result
/// these tests assert on, not a failure. The BMC comes along to read the
/// records the item links.
async fn first_stream_payload(
    vendor: &str,
) -> Result<(Arc<Bmc>, Result<EventStreamPayload, impl std::fmt::Debug>), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let root_id = ODataId::service_root();

    bmc.expect(Expect::get(&root_id, service_root(&root_id, vendor)));
    let service_root = ServiceRoot::new(bmc.clone()).await?;

    bmc.expect(Expect::get(EVENT_SERVICE_ID, event_service()));
    let event_service = service_root
        .event_service()
        .await?
        .expect("service root advertises an EventService");

    bmc.expect(Expect::stream(SSE_URI, json!([event_payload()])));
    let mut events = event_service.events().await?;

    let payload = events.next().await.expect("stream yields one payload");
    Ok((bmc, payload))
}

fn service_root(root_id: &ODataId, vendor: &str) -> Value {
    json!({
        ODATA_ID: root_id,
        ODATA_TYPE: SERVICE_ROOT_DATA_TYPE,
        "Id": "RootService",
        "Name": "RootService",
        "Vendor": vendor,
        "EventService": { ODATA_ID: EVENT_SERVICE_ID },
        "Links": {
            "Sessions": { ODATA_ID: format!("{root_id}/SessionService/Sessions") }
        },
    })
}

fn event_service() -> Value {
    json!({
        ODATA_ID: EVENT_SERVICE_ID,
        ODATA_TYPE: EVENT_SERVICE_DATA_TYPE,
        "Id": "EventService",
        "Name": "Event Service",
        "ServerSentEventUri": SSE_URI,
    })
}

/// An event as the firmware sends it: note `EventTimestamp` without an
/// offset.
fn event_payload() -> Value {
    json!({
        ODATA_TYPE: EVENT_DATA_TYPE,
        "Context": "SSE",
        "Id": EVENT_ID,
        "Name": "Event Array",
        "Events": [
            {
                "EventId": EVENT_ID,
                "EventTimestamp": "2026-12-14T07:01:24",
                "EventType": "Alert",
                "MemberId": "0",
                "Message": "Test BMC event",
                "MessageArgs": [],
                "MessageId": "SupermicroMEL.1.0.AttemptConnect",
                "MessageSeverity": "Warning",
            }
        ],
    })
}
