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

use nv_redfish::schema::computer_system_collection::ComputerSystemCollection;
use nv_redfish::schema::memory_collection::MemoryCollection;
use nv_redfish_core::CollectionPage;
use serde_json::json;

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
    assert_eq!(page.collection_info().members_count, Some(12));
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
    assert_eq!(page.collection_info().members_count, None);
    assert_eq!(page.members_next_link, None);
    document["Members@odata.count"] = json!(0);
    document["Members@odata.nextLink"] = json!(null);
    let page: ComputerSystemCollection = serde_json::from_value(document).expect("empty page");
    assert_eq!(page.collection_info().members_count, Some(0));
    assert_eq!(page.members_next_link, None);
}
