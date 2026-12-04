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

//! Integration tests of Task Service.

use std::error::Error as StdError;
use std::io::Error as IoError;
use std::io::ErrorKind;
use std::sync::Arc;

use nv_redfish::core::AsyncTask;
use nv_redfish::core::ODataId;
use nv_redfish::schema::resource::Health as TaskStatus;
use nv_redfish::schema::task::TaskState;
use nv_redfish::ServiceRoot;
use nv_redfish_tests::Bmc;
use nv_redfish_tests::Expect;
use nv_redfish_tests::ODATA_ID;
use nv_redfish_tests::ODATA_TYPE;
use serde_json::json;
use tokio::test;

const TASK_SERVICE_PATH: &str = "/redfish/v1/TaskService";
const TASK_PATH: &str = "/redfish/v1/TaskService/Tasks/42";

#[test]
async fn task_link_fetch_exposes_schema_fields() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());

    let valid_tasks = [
        (TASK_PATH, None),
        ("/redfish/v1/TaskService/TaskMonitors/42", Some(TASK_PATH)),
        ("/redfish/v1/TaskService/Tasks/43", Some(TASK_PATH)),
    ];

    bmc.expect(Expect::get(
        "/redfish/v1",
        json!({
            ODATA_ID: "/redfish/v1",
            ODATA_TYPE: "#ServiceRoot.v1_13_0.ServiceRoot",
            "Id": "RootService",
            "Name": "Root Service",
            "Tasks": {
                ODATA_ID: TASK_SERVICE_PATH
            },
            "Links": {
                "Sessions": {
                    ODATA_ID: "/redfish/v1/SessionService/Sessions"
                }
            }
        }),
    ));

    bmc.expect(Expect::get(
        TASK_SERVICE_PATH,
        json!({
            ODATA_ID: TASK_SERVICE_PATH,
            ODATA_TYPE: "#TaskService.v1_1_4.TaskService",
            "Id": "TaskService",
            "Name": "Task Service",
            "Tasks": {
                ODATA_ID: "/redfish/v1/TaskService/Tasks"
            }
        }),
    ));

    for _ in valid_tasks {
        bmc.expect(Expect::get(
            TASK_PATH,
            json!({
                ODATA_ID: TASK_PATH,
                ODATA_TYPE: "#Task.v1_4_3.Task",
                "Id": "42",
                "Name": "Task 42",
                "TaskState": "Running",
                "TaskStatus": "OK",
                "PercentComplete": 55,
                "Messages": [{
                    "MessageId": "Base.1.0.TaskMessage",
                    "Message": "Task message."
                }]
            }),
        ));
    }

    let root = ServiceRoot::new(bmc).await?;
    let task_service = root
        .task_service()
        .await?
        .ok_or_else(|| IoError::new(ErrorKind::NotFound, "expected task service"))?;

    for (location, task) in valid_tasks {
        let async_task = AsyncTask {
            location: ODataId::from(location.to_string()).into(),
            retry_after: None,
            task: task.map(|uri| ODataId::from(uri.to_string())),
        };

        let task_link = task_service.task_link(async_task)?;

        assert_eq!(task_link.odata_id().to_string(), TASK_PATH);

        let task = task_link.fetch().await?;

        assert_eq!(task.task_state, Some(TaskState::Running));
        assert_eq!(task.task_status, Some(TaskStatus::Ok));
        assert_eq!(task.percent_complete.flatten(), Some(55));

        let messages = task
            .messages
            .iter()
            .flatten()
            .filter_map(|message| message.message.as_deref())
            .collect::<Vec<_>>();

        assert_eq!(messages, vec!["Task message."]);
    }

    let invalid_location = "/redfish/v1/Managers/iDRAC.Embedded.1/Oem/Dell/Jobs/1";
    let collection_location = "/redfish/v1/TaskService/Tasks";

    for (location, task, expected_location) in [
        (invalid_location, None, invalid_location),
        (collection_location, None, collection_location),
        (TASK_PATH, Some(invalid_location), invalid_location),
        (TASK_PATH, Some(collection_location), collection_location),
    ] {
        let async_task = AsyncTask {
            location: ODataId::from(location.to_string()).into(),
            retry_after: None,
            task: task.map(|uri| ODataId::from(uri.to_string())),
        };

        let result = task_service.task_link(async_task);

        let Err(error) = result else {
            return Err(format!("expected invalid task location: {expected_location}").into());
        };

        assert_eq!(
            error.to_string(),
            format!(
                "Task location {expected_location} is not in TaskService Tasks collection /redfish/v1/TaskService/Tasks"
            )
        );
    }

    Ok(())
}

#[test]
async fn tasks_lists_member_links() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let tasks_path = "/redfish/v1/TaskService/Tasks";

    bmc.expect(Expect::get(
        "/redfish/v1",
        json!({
            ODATA_ID: "/redfish/v1",
            ODATA_TYPE: "#ServiceRoot.v1_13_0.ServiceRoot",
            "Id": "RootService",
            "Name": "Root Service",
            "Tasks": { ODATA_ID: TASK_SERVICE_PATH },
            "Links": {
                "Sessions": { ODATA_ID: "/redfish/v1/SessionService/Sessions" }
            }
        }),
    ));
    bmc.expect(Expect::get(
        TASK_SERVICE_PATH,
        json!({
            ODATA_ID: TASK_SERVICE_PATH,
            ODATA_TYPE: "#TaskService.v1_1_4.TaskService",
            "Id": "TaskService",
            "Name": "Task Service",
            "Tasks": { ODATA_ID: tasks_path }
        }),
    ));
    bmc.expect(Expect::get(
        tasks_path,
        json!({
            ODATA_ID: tasks_path,
            ODATA_TYPE: "#TaskCollection.TaskCollection",
            "Name": "Task Collection",
            "Members": [{ ODATA_ID: TASK_PATH }],
            "Members@odata.count": 1
        }),
    ));
    bmc.expect(Expect::get(
        TASK_PATH,
        json!({
            ODATA_ID: TASK_PATH,
            ODATA_TYPE: "#Task.v1_4_3.Task",
            "Id": "42",
            "Name": "Task 42",
            "TaskState": "Completed"
        }),
    ));

    let root = ServiceRoot::new(bmc).await?;
    let tasks = root
        .task_service()
        .await?
        .ok_or_else(|| IoError::new(ErrorKind::NotFound, "expected task service"))?
        .tasks()
        .ok_or_else(|| IoError::new(ErrorKind::NotFound, "expected Tasks collection"))?;
    assert_eq!(tasks.odata_id().to_string(), tasks_path);

    let links = tasks.member_links().await?;
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].odata_id().to_string(), TASK_PATH);
    assert_eq!(
        links[0].fetch().await?.task_state,
        Some(TaskState::Completed)
    );

    Ok(())
}
