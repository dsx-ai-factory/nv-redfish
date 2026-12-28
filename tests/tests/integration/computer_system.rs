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
//! Integration tests for Computer System resources.

use std::error::Error as StdError;
use std::sync::Arc;

use nv_redfish::account::AccountServiceConfig;
use nv_redfish::computer_system::BootOptionReference;
use nv_redfish::computer_system::BootOptionUpdate;
use nv_redfish::computer_system::BootUpdate;
use nv_redfish::computer_system::ComputerSystem;
use nv_redfish::computer_system::ComputerSystemUpdate;
use nv_redfish::computer_system::SecureBootUpdate;
use nv_redfish::computer_system::SystemCollection;
use nv_redfish::resource::ResetType;
use nv_redfish::Error;
use nv_redfish::ServiceRoot;
use nv_redfish_core::ModificationResponse;
use nv_redfish_core::ODataId;
use nv_redfish_core::Uuid;
use nv_redfish_quirks::RootEvidence;
use nv_redfish_tests::ami_viking_service_root;
use nv_redfish_tests::anonymous_1_9_service_root;
use nv_redfish_tests::assert_empty;
use nv_redfish_tests::assert_task;
use nv_redfish_tests::async_task;
use nv_redfish_tests::expect_redfish_reset_action;
use nv_redfish_tests::json_merge;
use nv_redfish_tests::liteon_powershelf_service_root;
use nv_redfish_tests::redfish_action_payload;
use nv_redfish_tests::redfish_empty_actions_payload;
use nv_redfish_tests::Bmc;
use nv_redfish_tests::Expect;
use nv_redfish_tests::ODATA_ID;
use nv_redfish_tests::ODATA_TYPE;

use serde_json::json;
use serde_json::Value;
use tokio::test;

const SERVICE_ROOT_DATA_TYPE: &str = "#ServiceRoot.v1_13_0.ServiceRoot";
const SYSTEM_COLLECTION_DATA_TYPE: &str = "#ComputerSystemCollection.ComputerSystemCollection";
const SYSTEM_DATA_TYPE: &str = "#ComputerSystem.v1_20_0.ComputerSystem";
const BOOT_OPTION_COLLECTION_DATA_TYPE: &str = "#BootOptionCollection.BootOptionCollection";
const BOOT_OPTION_DATA_TYPE: &str = "#BootOption.v1_0_4.BootOption";
const SECURE_BOOT_DATA_TYPE: &str = "#SecureBoot.v1_1_0.SecureBoot";

#[test]
async fn secure_boot_typed_update_uses_uri_and_maps_entity() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let secure_boot_id = format!("{}/SecureBoot", ids.system_id);
    let system = get_system(
        bmc.clone(),
        &ids,
        computer_system(&ids, json!({ "SecureBoot": { ODATA_ID: &secure_boot_id } })),
    )
    .await?;

    bmc.expect(Expect::get(
        &secure_boot_id,
        json!({
            ODATA_ID: &secure_boot_id,
            ODATA_TYPE: SECURE_BOOT_DATA_TYPE,
            "Id": "SecureBoot",
            "Name": "Secure Boot",
            "SecureBootEnable": false
        }),
    ));
    let secure_boot = system
        .secure_boot()
        .await?
        .ok_or_else(|| std::io::Error::other("missing secure boot"))?;
    let update = SecureBootUpdate::builder()
        .with_secure_boot_enable(true)
        .build();

    bmc.expect(Expect::update(
        &secure_boot_id,
        json!({ "SecureBootEnable": true }),
        json!({
            ODATA_ID: &secure_boot_id,
            ODATA_TYPE: SECURE_BOOT_DATA_TYPE,
            "Id": "SecureBoot",
            "Name": "Secure Boot",
            "SecureBootEnable": true
        }),
    ));

    let ModificationResponse::Entity(updated) = secure_boot.update(&update).await? else {
        return Err(std::io::Error::other("expected secure boot entity response").into());
    };
    assert_eq!(updated.secure_boot_enable(), Some(true));

    Ok(())
}

#[test]
async fn reset_invokes_computer_system_reset_action() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let action_target = format!("{}/Actions/ComputerSystem.Reset", ids.system_id);
    let system = get_system(
        bmc.clone(),
        &ids,
        computer_system(
            &ids,
            redfish_action_payload("ComputerSystem.Reset", &action_target),
        ),
    )
    .await?;

    expect_redfish_reset_action(&bmc, &action_target, Some("GracefulRestart"));

    assert!(matches!(
        system.reset(Some(ResetType::GracefulRestart)).await?,
        ModificationResponse::Entity(())
    ));

    expect_redfish_reset_action(&bmc, &action_target, None);

    assert!(matches!(
        system.reset(None).await?,
        ModificationResponse::Entity(())
    ));

    Ok(())
}

#[test]
async fn set_boot_order_preserves_task_and_empty_responses() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();

    let system = get_system(
        bmc.clone(),
        &ids,
        computer_system(&ids, json!({ "Boot": { "BootOrder": ["Boot0001"] } })),
    )
    .await?;

    let task_id = "/redfish/v1/TaskService/Tasks/52";

    bmc.expect(Expect::update_task(
        &ids.system_id,
        json!({ "Boot": { "BootOrder": ["Boot0002"] } }),
        async_task(task_id, 7),
    ));

    assert_task(
        system
            .set_boot_order(vec![BootOptionReference::new("Boot0002".into())])
            .await?,
        task_id,
        7,
    );

    bmc.expect(Expect::update_empty(
        &ids.system_id,
        json!({ "Boot": { "BootOrder": ["Boot0003"] } }),
    ));

    assert_empty(
        system
            .set_boot_order(vec![BootOptionReference::new("Boot0003".into())])
            .await?,
    );

    Ok(())
}

#[test]
async fn computer_system_update_preserves_reference_response() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let service_root = expect_nvidia_dpu_service_root(bmc.clone(), &ids).await?;
    bmc.expect(Expect::expand(
        &ids.systems_id,
        json!({
            ODATA_ID: &ids.systems_id,
            ODATA_TYPE: SYSTEM_COLLECTION_DATA_TYPE,
            "Id": resource_name(&ids.systems_id),
            "Name": "Computer System Collection",
            "Members": [
                computer_system(&ids, json!({ "HostName": "old-host", "UUID": "" }))
            ]
        }),
    ));
    let mut systems = service_root
        .systems()
        .await?
        .ok_or("systems missing")?
        .members()
        .await?;

    let system = systems.pop().ok_or("computer system missing")?;

    assert!(matches!(&system.raw().uuid, Some(Some(guid)) if guid.as_uuid().is_none()));

    let update = ComputerSystemUpdate::builder()
        .with_host_name("new-host".into())
        .build();

    bmc.expect(Expect::update(
        &ids.system_id,
        json!({ "HostName": "new-host" }),
        json!({ ODATA_ID: &ids.system_id }),
    ));
    bmc.expect(Expect::get(
        &ids.system_id,
        computer_system(&ids, json!({ "HostName": "new-host", "UUID": "" })),
    ));

    let ModificationResponse::Entity(updated) = system.update(&update).await? else {
        return Err("expected computer system entity response".into());
    };

    assert_eq!(updated.raw().host_name, Some(Some("new-host".into())));

    assert!(matches!(&updated.raw().uuid, Some(Some(guid)) if guid.as_uuid().is_none()));

    Ok(())
}

#[test]
async fn set_boot_order_uses_advertised_settings_resource() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let settings_id = format!("{}/SD", ids.system_id);
    let system = get_system(
        bmc.clone(),
        &ids,
        computer_system(
            &ids,
            json!({
                "@Redfish.Settings": {
                    "SettingsObject": { ODATA_ID: &settings_id }
                },
                "Boot": { "BootOrder": ["Boot0001"] }
            }),
        ),
    )
    .await?;

    bmc.expect(Expect::update(
        &settings_id,
        json!({ "Boot": { "BootOrder": ["Boot0002"] } }),
        json!({ ODATA_ID: &settings_id }),
    ));
    bmc.expect(Expect::get(
        &settings_id,
        json!({
            ODATA_ID: &settings_id,
            ODATA_TYPE: SYSTEM_DATA_TYPE,
            "Id": "SD",
            "Name": "System Settings",
            "Boot": { "BootOrder": ["Boot0002"] }
        }),
    ));

    assert!(matches!(
        system
            .set_boot_order(vec![BootOptionReference::new("Boot0002".into())])
            .await?,
        ModificationResponse::Entity(_)
    ));
    Ok(())
}

#[test]
async fn settings_follows_advertised_reference_and_handles_absence() -> Result<(), Box<dyn StdError>>
{
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let settings_id = format!("{}/SD", ids.system_id);
    let system = get_system(
        bmc.clone(),
        &ids,
        computer_system(
            &ids,
            json!({
                "@Redfish.Settings": {
                    "SettingsObject": { ODATA_ID: &settings_id }
                },
                "Boot": { "BootOrder": ["Boot0001"] }
            }),
        ),
    )
    .await?;

    let settings_etag = "W/\"system-settings\"";
    bmc.expect(Expect::get(
        &settings_id,
        json!({
            ODATA_ID: &settings_id,
            ODATA_TYPE: SYSTEM_DATA_TYPE,
            "@odata.etag": settings_etag,
            "Id": "SD",
            "Name": "System Settings",
            "Boot": { "BootOrder": ["Boot0002"] }
        }),
    ));
    let settings = system.settings().await?.ok_or("settings object missing")?;
    assert_eq!(settings.raw().id, "SD");
    assert_eq!(
        settings.boot_order(),
        Some(vec![BootOptionReference::new("Boot0002")])
    );

    bmc.expect(Expect::update_with_etag(
        &settings_id,
        Some(settings_etag),
        json!({ "Boot": { "BootOrder": ["Boot0003"] } }),
        json!({ ODATA_ID: &settings_id }),
    ));
    bmc.expect(Expect::get(
        &settings_id,
        json!({
            ODATA_ID: &settings_id,
            ODATA_TYPE: SYSTEM_DATA_TYPE,
            "Id": "SD",
            "Name": "System Settings",
            "Boot": { "BootOrder": ["Boot0003"] }
        }),
    ));
    let update = ComputerSystemUpdate::builder()
        .with_boot(
            BootUpdate::builder()
                .with_boot_order(vec!["Boot0003".into()])
                .build(),
        )
        .build();
    assert!(matches!(
        settings.update(&update).await?,
        ModificationResponse::Entity(_)
    ));

    let system = get_system(bmc.clone(), &ids, computer_system(&ids, json!({}))).await?;
    assert!(system.settings().await?.is_none());
    Ok(())
}

// Lenovo HS350X V3 AMI firmware returns `AliasBootOrder: [null]` from its `SD` settings object.
#[test]
async fn settings_object_accepts_null_alias_boot_order_entries() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let settings_id = format!("{}/SD", ids.system_id);
    let system = get_system(
        bmc.clone(),
        &ids,
        computer_system(
            &ids,
            json!({
                "@Redfish.Settings": {
                    "SettingsObject": { ODATA_ID: &settings_id }
                },
                "Boot": { "BootOrder": ["Boot0001"] }
            }),
        ),
    )
    .await?;

    bmc.expect(Expect::update(
        &settings_id,
        json!({ "Boot": { "BootOrder": ["Boot0002"] } }),
        json!({ ODATA_ID: &settings_id }),
    ));
    bmc.expect(Expect::get(
        &settings_id,
        json!({
            ODATA_ID: &settings_id,
            ODATA_TYPE: SYSTEM_DATA_TYPE,
            "Id": "SD",
            "Name": "System Settings",
            "Boot": { "AliasBootOrder": [null], "BootOrder": ["Boot0002"] }
        }),
    ));

    let ModificationResponse::Entity(settings) = system
        .set_boot_order(vec![BootOptionReference::new("Boot0002".into())])
        .await?
    else {
        panic!("settings object PATCH answers with the entity");
    };
    let raw = settings.raw();
    let boot = raw.boot.as_ref().unwrap();
    assert_eq!(boot.alias_boot_order, Some(Some(vec![None])));
    Ok(())
}

#[test]
async fn boot_option_settings_routes_to_advertised_sd_and_preserves_outcomes(
) -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let boot_options_id = format!("{}/BootOptions", ids.system_id);
    let boot_option_id = format!("{boot_options_id}/Boot0001");
    let settings_id = format!("{boot_option_id}/SD");
    let system = get_system(
        bmc.clone(),
        &ids,
        computer_system(
            &ids,
            json!({
                "Boot": {
                    "BootOptions": { ODATA_ID: &boot_options_id }
                }
            }),
        ),
    )
    .await?;
    bmc.expect(Expect::expand(
        &boot_options_id,
        json!({
            ODATA_ID: &boot_options_id,
            ODATA_TYPE: BOOT_OPTION_COLLECTION_DATA_TYPE,
            "Name": "Boot Options",
            "Members": [{
                ODATA_ID: &boot_option_id,
                ODATA_TYPE: BOOT_OPTION_DATA_TYPE,
                "Id": "Boot0001",
                "Name": "Boot0001",
                "BootOptionReference": "Boot0001",
                "BootOptionEnabled": true,
                "@Redfish.Settings": {
                    "SettingsObject": { ODATA_ID: &settings_id }
                }
            }]
        }),
    ));
    let mut options = system
        .boot_options()
        .await?
        .ok_or("boot options missing")?
        .members()
        .await?;
    let option = options.pop().ok_or("boot option missing")?;
    let update = BootOptionUpdate::builder()
        .with_boot_option_enabled(false)
        .build();
    bmc.expect(Expect::update(
        &boot_option_id,
        json!({ "BootOptionEnabled": false }),
        json!({
            ODATA_ID: &boot_option_id,
            ODATA_TYPE: BOOT_OPTION_DATA_TYPE,
            "Id": "Boot0001",
            "Name": "Boot0001",
            "BootOptionReference": "Boot0001",
            "BootOptionEnabled": false
        }),
    ));
    assert!(matches!(
        option.update(&update).await?,
        ModificationResponse::Entity(_)
    ));

    bmc.expect(Expect::get(
        &settings_id,
        json!({
            ODATA_ID: &settings_id,
            ODATA_TYPE: BOOT_OPTION_DATA_TYPE,
            "Id": "Boot0001",
            "Name": "Boot0001 Settings",
            "BootOptionReference": "Boot0001",
            "BootOptionEnabled": true
        }),
    ));
    let settings = option
        .settings()
        .await?
        .ok_or("boot option settings missing")?;

    bmc.expect(Expect::update_task(
        &settings_id,
        json!({ "BootOptionEnabled": false }),
        async_task("/redfish/v1/TaskService/Tasks/boot-option", 3),
    ));
    assert_task(
        settings.update(&update).await?,
        "/redfish/v1/TaskService/Tasks/boot-option",
        3,
    );
    bmc.expect(Expect::update_empty(
        &settings_id,
        json!({ "BootOptionEnabled": false }),
    ));
    assert_empty(settings.update(&update).await?);
    Ok(())
}

#[test]
async fn reset_returns_action_not_available_when_computer_system_reset_is_absent(
) -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let system = get_system(
        bmc.clone(),
        &ids,
        computer_system(&ids, redfish_empty_actions_payload()),
    )
    .await?;

    assert!(matches!(
        system.reset(Some(ResetType::GracefulRestart)).await,
        Err(nv_redfish::Error::ActionNotAvailable)
    ));

    Ok(())
}

#[test]
async fn dell_wrong_last_reset_time_workaround() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let computer_system = computer_system(
        &ids,
        json!({ "LastResetTime": "0000-00-00T00:00:00+00:00" }),
    );
    let systems = get_systems(bmc.clone(), &ids, "Dell", vec![computer_system]).await?;

    let members = systems.members().await?;
    assert_eq!(members.len(), 1);
    let system = &members[0];
    assert!(system.raw().last_reset_time.is_none());

    Ok(())
}

#[test]
async fn dell_wrong_boot_progress_last_state_time_workaround() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let computer_system = computer_system(
        &ids,
        json!({
            "PowerState": "Off",
            "LastResetTime": "0000-00-00T00:00:00+00:00",
            "BootProgress": { "LastState": "None", "LastStateTime": "00:00:00Z" }
        }),
    );
    let systems = get_systems(bmc.clone(), &ids, "Dell", vec![computer_system]).await?;

    let members = systems.members().await?;
    assert_eq!(members.len(), 1);
    let raw = members[0].raw();
    let progress = raw
        .boot_progress
        .as_ref()
        .and_then(Option::as_ref)
        .ok_or("BootProgress is kept")?;
    assert!(progress.last_state_time.is_none());

    Ok(())
}

#[test]
async fn ami_viking_missing_root_systems_nav_workaround() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let computer_system = computer_system(&ids, json!({}));
    let service_root = expect_viking_service_root_without_systems(bmc.clone(), &ids).await?;
    let collection = json!({
        ODATA_ID: &ids.systems_id,
        ODATA_TYPE: &SYSTEM_COLLECTION_DATA_TYPE,
        "Id": resource_name(&ids.systems_id),
        "Name": "Computer System Collection",
        "Members": [computer_system]
    });

    bmc.expect(Expect::get(&ids.systems_id, &collection));
    let links = service_root.system_links().await?.unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].odata_id().to_string(), ids.system_id);

    bmc.expect(Expect::get(&ids.systems_id, &collection));
    let systems = service_root.systems().await?.unwrap();
    let members = systems.members().await?;
    assert_eq!(members.len(), 1);

    Ok(())
}

#[test]
async fn liteon_f16_missing_root_systems_is_not_probed() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let service_root = expect_liteon_powershelf_service_root_without_systems(bmc, &ids).await?;

    // No GET is expected for any unadvertised root resource.
    assert!(service_root.systems().await?.is_none());
    assert!(service_root.chassis().await?.is_none());
    assert!(service_root.managers().await?.is_none());
    assert!(service_root.update_service().await?.is_none());

    Ok(())
}

#[test]
async fn anonymous_1_9_0_missing_root_systems_is_not_probed() -> Result<(), Box<dyn StdError>> {
    // Lite-On and Delta shelves can both have this vendor-less root.
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let service_root = expect_anonymous_1_9_service_root_without_systems(bmc, &ids).await?;

    assert!(service_root.systems().await?.is_none());
    assert!(service_root.chassis().await?.is_none());
    assert!(service_root.managers().await?.is_none());
    assert!(service_root.update_service().await?.is_none());

    Ok(())
}

#[test]
async fn power_shelf_advertised_systems_are_read() -> Result<(), Box<dyn StdError>> {
    let ids = computer_system_ids();
    let fields = json!({ "Systems": { ODATA_ID: &ids.systems_id } });
    for root in [
        liteon_powershelf_service_root(&ids.root_id, fields.clone()),
        anonymous_1_9_service_root(&ids.root_id, fields),
    ] {
        let bmc = Arc::new(Bmc::default());
        bmc.expect(Expect::get(&ids.root_id, root));
        let service_root = ServiceRoot::new(bmc.clone()).await?;
        bmc.expect(Expect::get(
            &ids.systems_id,
            json!({
                ODATA_ID: &ids.systems_id,
                ODATA_TYPE: &SYSTEM_COLLECTION_DATA_TYPE,
                "Name": "Computer System Collection",
                "Members": [computer_system(&ids, json!({}))]
            }),
        ));

        let systems = service_root.systems().await?.unwrap();
        assert_eq!(systems.members().await?.len(), 1);
    }

    Ok(())
}

#[test]
async fn nvidia_dpu_system_reads_accept_valid_and_empty_uuids() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let linked_id = format!("{}/Linked", ids.systems_id);
    let valid_inline_id = format!("{}/ValidInline", ids.systems_id);
    let valid_linked_id = format!("{}/ValidLinked", ids.systems_id);
    let valid_uuid = Uuid::parse_str("12345678-1234-4234-8234-123456789abc")?;

    let root = expect_nvidia_dpu_service_root(bmc.clone(), &ids).await?;

    bmc.expect(Expect::expand(
        &ids.systems_id,
        json!({
            ODATA_ID: &ids.systems_id,
            ODATA_TYPE: SYSTEM_COLLECTION_DATA_TYPE,
            "Name": "Computer System Collection",
            "Members": [
                computer_system(&ids, json!({ "UUID": "" })),
                computer_system(&ids, json!({ ODATA_ID: &valid_inline_id, "UUID": valid_uuid })),
                { ODATA_ID: &linked_id },
                { ODATA_ID: &valid_linked_id },
            ],
        }),
    ));

    for (id, uuid) in [
        (&linked_id, json!("")),
        (&valid_linked_id, json!(valid_uuid)),
    ] {
        bmc.expect(Expect::get(
            id,
            computer_system(&ids, json!({ ODATA_ID: id, "UUID": uuid })),
        ));
    }

    let collection = root.systems().await?.ok_or("system collection missing")?;
    let members = collection.members().await?;

    let expected = [
        (ids.system_id, None),
        (valid_inline_id, Some(&valid_uuid)),
        (linked_id, None),
        (valid_linked_id, Some(&valid_uuid)),
    ];

    assert_eq!(members.len(), expected.len());

    for (member, (id, expected_uuid)) in members.iter().zip(expected) {
        let id = ODataId::from(id);
        let raw = member.raw();

        assert_eq!(raw.odata_id, id);

        let guid = raw
            .uuid
            .as_ref()
            .and_then(Option::as_ref)
            .ok_or("system GUID missing")?;

        assert_eq!(guid.as_uuid(), expected_uuid, "{}", id);
    }

    Ok(())
}

// Check that collection with {"Members":null} returns empty collection for Bluefield BMC.
#[test]
async fn null_collection_member_test() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids_blue_field();
    let service_root = expect_nvidia_dpu_service_root_bf3(bmc.clone()).await?;

    bmc.expect(Expect::expand(
        &ids.systems_id,
        json!({
            ODATA_ID: &ids.systems_id,
            ODATA_TYPE: &SYSTEM_COLLECTION_DATA_TYPE,
            "Id": resource_name(&ids.systems_id),
            "Name": "Computer System Collection",
            "Members": [
                computer_system(&ids, json!({
                "Storage": { "@odata.id": "/redfish/v1/Systems/Bluefield/Storage" },
                "Boot": {
                    "BootOptions": {
                        "@odata.id": "/redfish/v1/Systems/Bluefield/BootOptions"
                    },
                }
                }))
            ]
        }),
    ));

    bmc.expect(Expect::expand(
        "/redfish/v1/Systems/Bluefield/BootOptions",
        json!({
            "@odata.id": "/redfish/v1/Systems/Bluefield/BootOptions",
            "@odata.type": "#BootOptionCollection.BootOptionCollection",
            "Members": null,
            "Members@odata.count": 0,
            "Name": "Boot Option Collection"
        }),
    ));

    bmc.expect(Expect::get(
        "/redfish/v1/AccountService",
        json!(
            {
                "@odata.id": "/redfish/v1/AccountService",
                "@odata.type": "#AccountService.v1_15_0.AccountService",
                "Name": "Account Service",
                "Accounts": {
                    "@odata.id": "/redfish/v1/AccountService/Accounts"
                },
                "Id": "AccountService",
                "MultiFactorAuth": {
                    "ClientCertificate": {
                        "Certificates": {
                            "@odata.id": "/redfish/v1/AccountService/MultiFactorAuth/ClientCertificate/Certificates",
                            "@odata.type": "#CertificateCollection.CertificateCollection",
                            "Members": null,
                            "Members@odata.count": 0
                        },
                    }
                }
            }
        ),
    ));

    bmc.expect(Expect::expand(
        "/redfish/v1/Systems/Bluefield/Storage",
        json!({
        "@odata.id": "/redfish/v1/Systems/Bluefield/Storage",
        "@odata.type": "#StorageCollection.StorageCollection",
        "Members": null,
        "Members@odata.count": 0,
        "Name": "Storage Collection"
        }),
    ));

    let systems = service_root.systems().await?.unwrap();
    let systems = systems.members().await?;
    let boot_options = systems[0].boot_options().await?;
    let members = boot_options.unwrap().members().await?;

    assert_eq!(members.len(), 0);

    let _account_service = service_root
        .account_service(AccountServiceConfig::standard())
        .await?
        .unwrap()
        .raw();

    let storage = systems[0].storage_controllers().await?.unwrap();
    assert_eq!(storage.len(), 0);

    Ok(())
}

fn system_page(ids: &ComputerSystemIds, members: &[Value], next: Option<&str>) -> Value {
    json!({
        ODATA_ID: &ids.systems_id,
        ODATA_TYPE: &SYSTEM_COLLECTION_DATA_TYPE,
        "Name": "Computer System Collection",
        "Members": members,
        "Members@odata.nextLink": next
    })
}

#[test]
async fn systems_follow_empty_pages_and_reuse_expanded_members() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let root = expect_service_root(bmc.clone(), &ids, "NVIDIA").await?;
    let second = format!("{}?$skip=1", ids.systems_id);
    let last = format!("{}?$skip=2", ids.systems_id);
    let mut first = system_page(&ids, &[computer_system(&ids, json!({}))], Some(&second));
    first["Members@odata.count"] = json!(1);
    bmc.expect(Expect::expand(&ids.systems_id, first));
    bmc.expect(Expect::get(&second, system_page(&ids, &[], Some(&last))));
    bmc.expect(Expect::get(
        &last,
        system_page(&ids, &system_references(&ids)[1..], None),
    ));
    let systems = root.systems().await?.unwrap();
    assert_eq!(systems.member_links().len(), 2);
    let id = second_system_id(&ids);
    bmc.expect(Expect::get(
        &id,
        computer_system(&ids, json!({ODATA_ID: &id, "Id": "System-2"})),
    ));
    let members = systems.members().await?;
    assert_eq!(members.len(), 2);
    assert_eq!(members[0].raw().id, "System-1");
    assert_eq!(members[1].raw().id, "System-2");
    Ok(())
}

#[test]
async fn system_links_reject_invalid_continuations() -> Result<(), Box<dyn StdError>> {
    let ids = computer_system_ids();
    for next in [
        &ids.systems_id[..],
        "?",
        "//example.invalid/path",
        "https://example.invalid/path",
        "/path#fragment",
    ] {
        let bmc = Arc::new(Bmc::default());
        let root = expect_service_root(bmc.clone(), &ids, "NVIDIA").await?;
        bmc.expect(Expect::get(
            &ids.systems_id,
            system_page(&ids, &system_references(&ids), Some(next)),
        ));
        assert!(matches!(root.system_links().await, Err(Error::Json(_))));
    }
    Ok(())
}

#[test]
async fn system_links_fail_instead_of_returning_a_partial_collection(
) -> Result<(), Box<dyn StdError>> {
    let ids = computer_system_ids();
    let next = format!("{}?$skip=1", ids.systems_id);
    let mut wrong_type = system_page(&ids, &[], None);
    wrong_type[ODATA_TYPE] = json!("#ChassisCollection.ChassisCollection");
    for response in [wrong_type, system_page(&ids, &[], Some(&next))] {
        let bmc = Arc::new(Bmc::default());
        let root = expect_service_root(bmc.clone(), &ids, "NVIDIA").await?;
        bmc.expect(Expect::get(
            &ids.systems_id,
            system_page(&ids, &system_references(&ids), Some(&next)),
        ));
        bmc.expect(Expect::get(&next, response));
        assert!(matches!(root.system_links().await, Err(Error::Json(_))));
    }
    Ok(())
}

#[test]
async fn system_links_preserve_child_expand() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let service_root = expect_service_root(bmc.clone(), &ids, "NVIDIA").await?;
    let next = format!("{}?$skip=1", ids.systems_id);
    let refs = system_references(&ids);
    bmc.expect(Expect::get(
        &ids.systems_id,
        system_page(&ids, &refs[..1], Some(&next)),
    ));
    bmc.expect(Expect::get(&next, system_page(&ids, &refs[1..], None)));
    let links = service_root.system_links().await?.unwrap();
    let boot_options_id = format!("{}/BootOptions", ids.system_id);
    expect_second_system_broken(
        &bmc,
        &ids,
        json!({ "Boot": { "BootOptions": { ODATA_ID: &boot_options_id } } }),
    );

    assert_eq!(links.len(), 2);
    let system = links[0].upgrade::<ComputerSystem<Bmc>>().await?;
    assert_eq!(system.raw().id, "System-1");
    assert!(links[1].upgrade::<ComputerSystem<Bmc>>().await.is_err());

    bmc.expect(Expect::expand(
        &boot_options_id,
        json!({
            ODATA_ID: &boot_options_id,
            ODATA_TYPE: BOOT_OPTION_COLLECTION_DATA_TYPE,
            "Name": "Boot Options",
            "Members": []
        }),
    ));
    let boot_options = system.boot_options().await?.ok_or("boot options missing")?;
    assert!(boot_options.members().await?.is_empty());

    Ok(())
}

#[test]
async fn system_members_fail_when_one_member_fails() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();
    let systems = get_systems(bmc.clone(), &ids, "NVIDIA", system_references(&ids)).await?;
    expect_second_system_broken(&bmc, &ids, json!({}));

    assert!(systems.members().await.is_err());

    Ok(())
}

fn second_system_id(ids: &ComputerSystemIds) -> String {
    format!("{}/System-2", ids.systems_id)
}

fn system_references(ids: &ComputerSystemIds) -> Vec<Value> {
    vec![
        json!({ ODATA_ID: &ids.system_id }),
        json!({ ODATA_ID: second_system_id(ids) }),
    ]
}

fn expect_second_system_broken(bmc: &Bmc, ids: &ComputerSystemIds, first_system: Value) {
    let second_id = second_system_id(ids);
    bmc.expect(Expect::get(
        &ids.system_id,
        computer_system(ids, first_system),
    ));
    bmc.expect(Expect::get(
        &second_id,
        computer_system(ids, json!({ ODATA_ID: &second_id, "Id": 2 })),
    ));
}

async fn get_systems(
    bmc: Arc<Bmc>,
    ids: &ComputerSystemIds,
    vendor: &str,
    members: Vec<Value>,
) -> Result<SystemCollection<Bmc>, Box<dyn StdError>> {
    let service_root = expect_service_root(bmc.clone(), ids, vendor).await?;
    let systems_name = resource_name(&ids.systems_id);
    if RootEvidence::from_root(&json!({ "Vendor": vendor })).vendor_is("Dell") {
        let refs: Vec<Value> = members
            .iter()
            .map(|member| json!({ ODATA_ID: member[ODATA_ID] }))
            .collect();

        bmc.expect(Expect::get(
            &ids.systems_id,
            json!({
                ODATA_ID: &ids.systems_id,
                ODATA_TYPE: &SYSTEM_COLLECTION_DATA_TYPE,
                "Id": systems_name,
                "Name": "Computer System Collection",
                "Members": refs,
                "Members@odata.count": members.len(),
            }),
        ));
        for member in &members {
            bmc.expect(Expect::get(
                member[ODATA_ID].as_str().unwrap_or_default(),
                member.clone(),
            ));
        }
    } else {
        bmc.expect(Expect::expand(
            &ids.systems_id,
            json!({
                ODATA_ID: &ids.systems_id,
                ODATA_TYPE: &SYSTEM_COLLECTION_DATA_TYPE,
                "Id": systems_name,
                "Name": "Computer System Collection",
                "Members": members
            }),
        ));
    }

    service_root
        .systems()
        .await
        .map(Option::unwrap)
        .map_err(Into::into)
}

async fn expect_nvidia_dpu_service_root(
    bmc: Arc<Bmc>,
    ids: &ComputerSystemIds,
) -> Result<ServiceRoot<Bmc>, Box<dyn StdError>> {
    bmc.expect(Expect::get(
        &ids.root_id,
        json!({
            ODATA_ID: &ids.root_id,
            ODATA_TYPE: SERVICE_ROOT_DATA_TYPE,
            "Id": "RootService",
            "Name": "RootService",
            "ProtocolFeaturesSupported": {
                "ExpandQuery": {
                    "NoLinks": true
                }
            },
            "Systems": { ODATA_ID: &ids.systems_id },
            "Vendor": "Nvidia",
            "Product": "Nvidia-BMCMezz",
            "Links": {
                "Sessions": {
                    ODATA_ID: format!("{}/SessionService/Sessions", ids.root_id),
                }
            },
        }),
    ));

    ServiceRoot::new(bmc).await.map_err(Into::into)
}

async fn expect_nvidia_dpu_service_root_bf3(
    bmc: Arc<Bmc>,
) -> Result<ServiceRoot<Bmc>, Box<dyn StdError>> {
    let root_id = ODataId::service_root();
    let systems_id = format!("{root_id}/Systems");
    bmc.expect(Expect::get(
        &root_id,
        json!({
            ODATA_ID: &root_id,
            ODATA_TYPE: "#ServiceRoot.v1_13_0.ServiceRoot",
            "AccountService": {
                "@odata.id": "/redfish/v1/AccountService"
            },
            "Id": "RootService",
            "Name": "RootService",
            "ProtocolFeaturesSupported": {
                "ExpandQuery": {
                    "NoLinks": true
                }
            },
            "Systems": { ODATA_ID: &systems_id },
            "Vendor": "Nvidia",
            "Product": "BlueField-3 DPU",
            "Links": {
                "Sessions": {
                    ODATA_ID: format!("{}/SessionService/Sessions", &root_id),
                }
            },
        }),
    ));

    ServiceRoot::new(bmc).await.map_err(Into::into)
}

async fn expect_service_root(
    bmc: Arc<Bmc>,
    ids: &ComputerSystemIds,
    vendor: &str,
) -> Result<ServiceRoot<Bmc>, Box<dyn StdError>> {
    bmc.expect(Expect::get(
        &ids.root_id,
        json!({
            ODATA_ID: &ids.root_id,
            ODATA_TYPE: &SERVICE_ROOT_DATA_TYPE,
            "Id": "RootService",
            "Name": "RootService",
            "ProtocolFeaturesSupported": {
                "ExpandQuery": {
                    "NoLinks": true
                }
            },
            "Systems": { ODATA_ID: &ids.systems_id },
            "Vendor": vendor,
            "Links": {
                "Sessions": {
                    ODATA_ID: format!("{}/SessionService/Sessions", ids.root_id),
                }
            },
        }),
    ));

    ServiceRoot::new(bmc).await.map_err(Into::into)
}

async fn expect_viking_service_root_without_systems(
    bmc: Arc<Bmc>,
    ids: &ComputerSystemIds,
) -> Result<ServiceRoot<Bmc>, Box<dyn StdError>> {
    bmc.expect(Expect::get(
        &ids.root_id,
        ami_viking_service_root(&ids.root_id, json!({})),
    ));
    ServiceRoot::new(bmc).await.map_err(Into::into)
}

async fn expect_anonymous_1_9_service_root_without_systems(
    bmc: Arc<Bmc>,
    ids: &ComputerSystemIds,
) -> Result<ServiceRoot<Bmc>, Box<dyn StdError>> {
    bmc.expect(Expect::get(
        &ids.root_id,
        anonymous_1_9_service_root(&ids.root_id, json!({})),
    ));
    ServiceRoot::new(bmc).await.map_err(Into::into)
}

async fn expect_liteon_powershelf_service_root_without_systems(
    bmc: Arc<Bmc>,
    ids: &ComputerSystemIds,
) -> Result<ServiceRoot<Bmc>, Box<dyn StdError>> {
    bmc.expect(Expect::get(
        &ids.root_id,
        liteon_powershelf_service_root(&ids.root_id, json!({})),
    ));
    ServiceRoot::new(bmc).await.map_err(Into::into)
}

#[test]
async fn viking_with_garbage_in_computer_systems() -> Result<(), Box<dyn StdError>> {
    // Viking response with the payload: HGX_Baseboard_0/LogServices/FDR should be filtered out.
    let bmc = Arc::new(Bmc::default());
    let ids = computer_system_ids();

    // Viking service root
    bmc.expect(Expect::get(
        &ids.root_id,
        ami_viking_service_root(
            &ids.root_id,
            json!({
                "Systems": { ODATA_ID: &ids.systems_id }
            }),
        ),
    ));

    let service_root = ServiceRoot::new(bmc.clone()).await?;

    // Collection with garbage entry that should be filtered out
    let dgx_id = format!("{}/DGX", ids.systems_id);
    let hgx_id = format!("{}/HGX_Baseboard_0", ids.systems_id);
    let garbage_id = format!("{}/HGX_Baseboard_0/LogServices/FDR", ids.systems_id);

    let next = format!("{}?$skip=1", ids.systems_id);
    let first = system_page(&ids, &[json!({ ODATA_ID: &dgx_id })], Some(&next));
    let second = system_page(
        &ids,
        &[
            json!({ ODATA_ID: &garbage_id }),
            json!({ ODATA_ID: &hgx_id }),
        ],
        None,
    );
    bmc.expect(Expect::get(&ids.systems_id, &first));
    bmc.expect(Expect::get(&next, &second));
    let links = service_root.system_links().await?.unwrap();
    let link_ids: Vec<_> = links
        .iter()
        .map(|link| link.odata_id().to_string())
        .collect();
    assert_eq!(link_ids, [dgx_id.clone(), hgx_id.clone()]);

    bmc.expect(Expect::get(&ids.systems_id, &first));
    bmc.expect(Expect::get(&next, &second));
    let systems = service_root.systems().await?.unwrap();
    bmc.expect(Expect::get(
        &dgx_id,
        computer_system(&ids, json!({ ODATA_ID: &dgx_id })),
    ));
    bmc.expect(Expect::get(
        &hgx_id,
        computer_system(&ids, json!({ ODATA_ID: &hgx_id })),
    ));

    let members = systems.members().await?;

    // Should only have DGX and HGX_Baseboard_0, not the garbage FDR entry
    assert_eq!(members.len(), 2);

    let member_ids: Vec<_> = members
        .iter()
        .map(|m| m.raw().odata_id.to_string())
        .collect();
    assert!(member_ids.contains(&dgx_id));
    assert!(member_ids.contains(&hgx_id));
    assert!(!member_ids.contains(&garbage_id));

    Ok(())
}

struct ComputerSystemIds {
    root_id: ODataId,
    systems_id: String,
    system_id: String,
}

fn computer_system_ids() -> ComputerSystemIds {
    let root_id = ODataId::service_root();
    let systems_id = format!("{root_id}/Systems");
    let system_id = format!("{systems_id}/System-1");
    ComputerSystemIds {
        root_id,
        systems_id,
        system_id,
    }
}

fn computer_system_ids_blue_field() -> ComputerSystemIds {
    let root_id = ODataId::service_root();
    let systems_id = format!("{root_id}/Systems");
    let system_id = format!("{systems_id}/Bluefield");
    ComputerSystemIds {
        root_id,
        systems_id,
        system_id,
    }
}

fn resource_name(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

fn computer_system(ids: &ComputerSystemIds, fields: Value) -> Value {
    let override_id = fields
        .as_object()
        .and_then(|obj| obj.get(ODATA_ID))
        .and_then(Value::as_str);

    let system_id = override_id.unwrap_or(ids.system_id.as_str());
    let name = resource_name(system_id);
    let base = json!({
        ODATA_ID: system_id,
        ODATA_TYPE: &SYSTEM_DATA_TYPE,
        "Id": name,
        "Name": name,
        "Status": {
            "Health": "OK",
            "State": "Enabled"
        }
    });
    json_merge([&base, &fields])
}

async fn get_system(
    bmc: Arc<Bmc>,
    ids: &ComputerSystemIds,
    member: Value,
) -> Result<ComputerSystem<Bmc>, Box<dyn StdError>> {
    let systems = get_systems(bmc, ids, "NVIDIA", vec![member]).await?;
    let mut members = systems.members().await?;
    members.pop().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "missing computer system").into()
    })
}
