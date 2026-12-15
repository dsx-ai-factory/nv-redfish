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

//! Integration tests for standard ComponentIntegrity and SPDM APIs.

use std::error::Error as StdError;
use std::sync::Arc;
use std::time::Duration;

use nv_redfish::certificate::CertificateType;
use nv_redfish::component_integrity::ComponentIntegrity;
use nv_redfish::component_integrity::ComponentIntegrityType;
use nv_redfish::core::AsyncTask;
use nv_redfish::Error;
use nv_redfish::ServiceRoot;
use nv_redfish_core::ODataId;
use nv_redfish_tests::json_merge;
use nv_redfish_tests::Bmc;
use nv_redfish_tests::Expect;
use nv_redfish_tests::ODATA_ID;
use nv_redfish_tests::ODATA_TYPE;
use serde_json::json;
use serde_json::Value;

const COLLECTION_ID: &str = "/redfish/v1/ComponentIntegrity";
const COMPONENT_ID: &str = "/redfish/v1/ComponentIntegrity/HGX_IRoT_GPU_0";
const CERTIFICATE_ID: &str = "/redfish/v1/Chassis/HGX_IRoT_GPU_0/Certificates/CertChain";
const VIKING_COMPONENT_ID: &str = "/redfish/v1/ComponentIntegrity/EROT_BIOS_0";
const VIKING_CERTIFICATE_ID: &str = "/redfish/v1/Chassis/EROT_BIOS_0/Certificates/CertChain";
const NVIDIA_ACTION_TARGET: &str = "/redfish/v1/ComponentIntegrity/HGX_IRoT_GPU_0/Actions/ComponentIntegrity.SPDMGetSignedMeasurements";
const VIKING_ACTION_TARGET: &str =
    "/redfish/v1/ComponentIntegrity/EROT_BIOS_0/Actions/SPDMGetSignedMeasurements";
const TASK_SERVICE_ID: &str = "/redfish/v1/TaskService";
const MONITOR_ID: &str = "/redfish/v1/TaskService/Tasks/HGX_14/Monitor";

#[tokio::test]
async fn component_integrity_follows_advertised_links_and_certificate(
) -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let component = component(bmc.clone(), NVIDIA_ACTION_TARGET).await?;

    assert_eq!(component.raw().id, "HGX_IRoT_GPU_0");
    assert_eq!(
        component.raw().component_integrity_type,
        ComponentIntegrityType::Spdm
    );
    assert_eq!(component.raw().component_integrity_enabled, Some(true));
    assert_eq!(
        component
            .spdm_get_signed_measurements_target()
            .map(ToString::to_string)
            .as_deref(),
        Some(NVIDIA_ACTION_TARGET)
    );

    bmc.expect(Expect::get(
        CERTIFICATE_ID,
        json!({
            ODATA_ID: CERTIFICATE_ID,
            ODATA_TYPE: "#Certificate.v1_5_0.Certificate",
            "CertificateString": "-----BEGIN CERTIFICATE-----\ncertificate\n-----END CERTIFICATE-----\n",
            "CertificateType": "PEMchain",
            "CertificateUsageTypes": ["Device"],
            "Id": "CertChain",
            "Name": "HGX_IRoT_GPU_0 Certificate Chain",
            "SPDM": {
                "SlotId": 0
            }
        }),
    ));

    let certificate = component
        .component_certificate()
        .await?
        .expect("SPDM certificate is advertised");
    let certificate = certificate.raw();
    assert_eq!(
        certificate.certificate_type,
        Some(Some(CertificateType::PeMchain))
    );
    assert_eq!(
        certificate
            .spdm
            .as_ref()
            .and_then(|spdm| spdm.slot_id.as_ref())
            .and_then(Option::as_ref),
        Some(&0)
    );

    Ok(())
}

#[tokio::test]
async fn viking_certificate_normalizes_pem_chain_spelling() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let component = component(bmc.clone(), VIKING_ACTION_TARGET).await?;

    bmc.expect(Expect::get(
        VIKING_CERTIFICATE_ID,
        json!({
            ODATA_ID: VIKING_CERTIFICATE_ID,
            ODATA_TYPE: "#CertificateCollection.CertificateCollection",
            "CertificateString": "-----BEGIN CERTIFICATE-----\ncertificate\n-----END CERTIFICATE-----\n",
            "CertificateType": "PEMChain",
            "Id": "CertChain",
            "Name": "EROT Certificate Chain",
            "SPDM": {
                "SlotId": 0
            }
        }),
    ));

    let certificate = component
        .component_certificate()
        .await?
        .expect("SPDM certificate is advertised")
        .raw();
    assert_eq!(
        certificate.certificate_type,
        Some(Some(CertificateType::PeMchain))
    );
    assert!(certificate.certificate_usage_types.is_none());
    assert_eq!(component.raw().component_integrity_type_version, "unknown");

    Ok(())
}

#[tokio::test]
async fn spdm_signed_measurements_return_synchronous_evidence() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let component = component(bmc.clone(), NVIDIA_ACTION_TARGET).await?;
    let nonce = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    bmc.expect(Expect::action(
        NVIDIA_ACTION_TARGET,
        json!({
            "Nonce": nonce,
            "SlotId": 0,
            "MeasurementIndices": [255]
        }),
        json!({
            "HashingAlgorithm": "TPM_ALG_SHA_512",
            "SignedMeasurements": "signed-evidence",
            "SigningAlgorithm": "TPM_ALG_ECDSA_ECC_NIST_P384",
            "Version": "1.1.0"
        }),
    ));

    let mut request = component
        .spdm_get_signed_measurements(Some(nonce.to_string()), Some(0), Some(vec![255]))
        .await?;
    let evidence = request
        .poll_result(bmc.as_ref())
        .await?
        .ok_or("expected synchronous signed measurements")?;
    assert_eq!(evidence.signed_measurements, "signed-evidence");
    assert_eq!(evidence.version, "1.1.0");

    Ok(())
}

#[tokio::test]
async fn spdm_signed_measurements_return_monitor_result() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let component = component(bmc.clone(), NVIDIA_ACTION_TARGET).await?;

    bmc.expect(Expect::action_task(
        NVIDIA_ACTION_TARGET,
        json!({}),
        async_task(MONITOR_ID),
    ));
    let mut request = component
        .spdm_get_signed_measurements(None, None, None)
        .await?;

    bmc.expect(Expect::poll_result(MONITOR_ID, evidence("monitor")));
    let evidence = request
        .poll_result(bmc.as_ref())
        .await?
        .ok_or("expected measurements from the Task Monitor")?;
    assert_eq!(evidence.signed_measurements, "monitor");

    Ok(())
}

#[tokio::test]
async fn spdm_signed_measurements_follow_monitor_result_location() -> Result<(), Box<dyn StdError>>
{
    let bmc = Arc::new(Bmc::default());
    let component = component(bmc.clone(), NVIDIA_ACTION_TARGET).await?;
    let data_id = format!("{NVIDIA_ACTION_TARGET}/data");

    bmc.expect(Expect::action_task(
        NVIDIA_ACTION_TARGET,
        json!({}),
        async_task(MONITOR_ID),
    ));
    let mut request = component
        .spdm_get_signed_measurements(None, None, None)
        .await?;

    bmc.expect(Expect::poll_pending(
        MONITOR_ID,
        None,
        Some(Duration::from_secs(30)),
    ));
    assert!(request.poll_result(bmc.as_ref()).await?.is_none());
    assert_eq!(request.retry_after(), Some(Duration::from_secs(30)));

    // The completed monitor names where the measurements are.
    bmc.expect(Expect::poll_result(
        MONITOR_ID,
        json!({ ODATA_ID: &data_id }),
    ));
    bmc.expect(Expect::poll_result(&data_id, evidence("data")));
    let evidence = request
        .poll_result(bmc.as_ref())
        .await?
        .ok_or("expected measurements from the result location")?;
    assert_eq!(evidence.signed_measurements, "data");

    Ok(())
}

#[tokio::test]
async fn viking_signed_measurements_poll_task_resource() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let component = component(bmc.clone(), VIKING_ACTION_TARGET).await?;
    let nonce = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let task_id = "/redfish/v1/TaskService/Tasks/89";

    // Viking answers the action with a Task body instead of a Task Monitor.
    bmc.expect(Expect::action(
        VIKING_ACTION_TARGET,
        json!({ "Nonce": nonce }),
        viking_task(task_id, "Running", json!({})),
    ));
    let mut request = component
        .spdm_get_signed_measurements(Some(nonce.to_string()), None, None)
        .await?;

    bmc.expect(Expect::poll_result(
        task_id,
        viking_task(task_id, "Running", json!({})),
    ));
    assert!(request.poll_result(bmc.as_ref()).await?.is_none());

    // The completed Task records where the measurements are; the typed poll
    // follows that Location once.
    let result_id =
        "/redfish/v1/ComponentIntegrity/EROT_BIOS_0/Actions/SPDMGetSignedMeasurements/Data";
    bmc.expect(Expect::poll_result(
        task_id,
        viking_task(
            task_id,
            "Completed",
            json!({ "Payload": { "HttpHeaders": [format!("Location: {result_id}")] } }),
        ),
    ));
    bmc.expect(Expect::poll_result(result_id, evidence("viking")));
    let evidence = request
        .poll_result(bmc.as_ref())
        .await?
        .ok_or("expected measurements from the Task payload Location")?;
    assert_eq!(evidence.signed_measurements, "viking");

    Ok(())
}

#[tokio::test]
async fn component_integrity_returns_none_when_not_advertised() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let root_id = ODataId::service_root();
    bmc.expect(Expect::get(&root_id, service_root(&root_id, false, false)));

    let root = ServiceRoot::new(bmc).await?;
    assert!(root.component_integrity().await?.is_none());

    Ok(())
}

/// Ingrasys lists `BlueField_0` without the required `TargetComponentURI`;
/// on that platform it reads with an empty link beside the other members,
/// and elsewhere it still fails the read.
#[tokio::test]
async fn a_member_without_a_target_uri_reads_only_where_the_platform_omits_it(
) -> Result<(), Box<dyn StdError>> {
    const BLUEFIELD_ID: &str = "/redfish/v1/ComponentIntegrity/BlueField_0";
    for (vendor, repaired) in [("Ingrasys", true), ("NVIDIA", false)] {
        let bmc = Arc::new(Bmc::default());
        let root_id = ODataId::service_root();
        let mut root = service_root(&root_id, true, false);
        root["Vendor"] = json!(vendor);
        bmc.expect(Expect::get(&root_id, root));
        let root = ServiceRoot::new(bmc.clone()).await?;

        bmc.expect(Expect::get(
            COLLECTION_ID,
            json!({
                ODATA_ID: COLLECTION_ID,
                ODATA_TYPE: "#ComponentIntegrityCollection.ComponentIntegrityCollection",
                "Name": "Component Integrity Collection",
                "Members": [{ ODATA_ID: BLUEFIELD_ID }, { ODATA_ID: COMPONENT_ID }],
                "Members@odata.count": 2
            }),
        ));
        let collection = root
            .component_integrity()
            .await?
            .expect("ComponentIntegrity is advertised");

        bmc.expect(Expect::get(
            BLUEFIELD_ID,
            json!({
                ODATA_ID: BLUEFIELD_ID,
                ODATA_TYPE: "#ComponentIntegrity.v1_0_0.ComponentIntegrity",
                "ComponentIntegrityEnabled": true,
                "ComponentIntegrityType": "SPDM",
                "ComponentIntegrityTypeVersion": "1.2.0",
                "Id": "BlueField_0",
                "Links": { "ComponentsProtected": [] },
                "Name": "SPDM Integrity for BlueField_0",
                "SPDM": { "Requester": { ODATA_ID: "/redfish/v1/Managers/" } }
            }),
        ));
        if repaired {
            bmc.expect(Expect::get(
                COMPONENT_ID,
                json!({
                    ODATA_ID: COMPONENT_ID,
                    ODATA_TYPE: "#ComponentIntegrity.v1_0_0.ComponentIntegrity",
                    "ComponentIntegrityEnabled": true,
                    "ComponentIntegrityType": "SPDM",
                    "ComponentIntegrityTypeVersion": "1.1.0",
                    "Id": "HGX_IRoT_GPU_0",
                    "Name": "SPDM Integrity for HGX_IRoT_GPU_0",
                    "TargetComponentURI": "/redfish/v1/Chassis/HGX_IRoT_GPU_0"
                }),
            ));
        }

        let members = collection.members().await;
        if repaired {
            let targets: Vec<_> = members?
                .iter()
                .map(|member| {
                    let raw = member.raw();
                    (raw.id.clone(), raw.target_component_uri.clone())
                })
                .collect();
            assert_eq!(
                targets,
                [
                    ("BlueField_0".to_string(), String::new()),
                    (
                        "HGX_IRoT_GPU_0".to_string(),
                        "/redfish/v1/Chassis/HGX_IRoT_GPU_0".to_string()
                    ),
                ],
                "{vendor}"
            );
        } else {
            assert!(matches!(members, Err(Error::Decode(_))), "{vendor}");
        }
    }

    Ok(())
}

#[tokio::test]
async fn spdm_signed_measurements_require_advertised_action() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let component = component_without_actions(bmc).await?;

    assert!(matches!(
        component
            .spdm_get_signed_measurements(None, None, None)
            .await,
        Err(Error::ActionNotAvailable)
    ));

    Ok(())
}

fn async_task(location: &str) -> AsyncTask {
    AsyncTask {
        location: ODataId::from(location.to_string()).into(),
        retry_after: None,
        task: None,
    }
}

fn evidence(signed_measurements: &str) -> Value {
    json!({
        "HashingAlgorithm": "TPM_ALG_SHA_384",
        "SignedMeasurements": signed_measurements,
        "SigningAlgorithm": "TPM_ALG_ECDSA_ECC_NIST_P384",
        "Version": "1.1.0"
    })
}

async fn component(
    bmc: Arc<Bmc>,
    action_target: &str,
) -> Result<ComponentIntegrity<Bmc>, Box<dyn StdError>> {
    let viking = action_target == VIKING_ACTION_TARGET;
    let component_id = if viking {
        VIKING_COMPONENT_ID
    } else {
        COMPONENT_ID
    };
    let certificate_id = if viking {
        VIKING_CERTIFICATE_ID
    } else {
        CERTIFICATE_ID
    };
    let action_info = format!("{component_id}/SPDMGetSignedMeasurementsActionInfo");
    let action = if viking {
        json!({
            "@redfish.ActionInfo": action_info,
            "target": action_target
        })
    } else {
        json!({
            "@Redfish.ActionInfo": action_info,
            "target": action_target
        })
    };
    component_with_actions(
        bmc,
        json!({
            "#ComponentIntegrity.SPDMGetSignedMeasurements": action
        }),
        component_id,
        certificate_id,
        viking,
    )
    .await
}

async fn component_without_actions(
    bmc: Arc<Bmc>,
) -> Result<ComponentIntegrity<Bmc>, Box<dyn StdError>> {
    component_with_actions(bmc, json!({}), COMPONENT_ID, CERTIFICATE_ID, false).await
}

async fn component_with_actions(
    bmc: Arc<Bmc>,
    actions: Value,
    component_id: &str,
    certificate_id: &str,
    viking: bool,
) -> Result<ComponentIntegrity<Bmc>, Box<dyn StdError>> {
    let root_id = ODataId::service_root();
    bmc.expect(Expect::get(&root_id, service_root(&root_id, true, viking)));
    let root = ServiceRoot::new(bmc.clone()).await?;

    bmc.expect(Expect::get(
        COLLECTION_ID,
        json!({
            ODATA_ID: COLLECTION_ID,
            ODATA_TYPE: "#ComponentIntegrityCollection.ComponentIntegrityCollection",
            "Name": "Component Integrity Collection",
            "Members": [{ ODATA_ID: component_id }],
            "Members@odata.count": 1
        }),
    ));
    let collection = root
        .component_integrity()
        .await?
        .expect("ComponentIntegrity is advertised");

    bmc.expect(Expect::get(
        component_id,
        json!({
            ODATA_ID: component_id,
            ODATA_TYPE: "#ComponentIntegrity.v1_0_0.ComponentIntegrity",
            "Actions": actions,
            "ComponentIntegrityEnabled": true,
            "ComponentIntegrityType": "SPDM",
            "ComponentIntegrityTypeVersion": if viking { "unknown" } else { "1.1.0" },
            "Id": if viking { "EROT_BIOS_0" } else { "HGX_IRoT_GPU_0" },
            "Links": {
                "ComponentsProtected": [{
                    ODATA_ID: "/redfish/v1/Systems/HGX_Baseboard_0/Processors/GPU_0"
                }]
            },
            "Name": if viking {
                "SPDM Integrity for EROT_BIOS_0"
            } else {
                "SPDM Integrity for HGX_IRoT_GPU_0"
            },
            "SPDM": {
                "IdentityAuthentication": {
                    "ResponderAuthentication": {
                        "ComponentCertificate": {
                            ODATA_ID: certificate_id
                        }
                    }
                },
                "Requester": {
                    ODATA_ID: "/redfish/v1/Managers/HGX_BMC_0"
                }
            },
            "TargetComponentURI": if viking {
                "/redfish/v1/Chassis/EROT_BIOS_0"
            } else {
                "/redfish/v1/Chassis/HGX_IRoT_GPU_0"
            }
        }),
    ));

    collection
        .members()
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| "expected one ComponentIntegrity member".into())
}

fn service_root(root_id: &ODataId, include_component_integrity: bool, viking: bool) -> Value {
    let mut root = json!({
        ODATA_ID: root_id,
        ODATA_TYPE: "#ServiceRoot.v1_19_0.ServiceRoot",
        "Id": "RootService",
        "Name": "Root service",
        "Links": {
            "Sessions": { ODATA_ID: "/redfish/v1/SessionService/Sessions" }
        },
        "Tasks": { ODATA_ID: TASK_SERVICE_ID }
    });
    if include_component_integrity {
        root["ComponentIntegrity"] = json!({ ODATA_ID: COLLECTION_ID });
    }
    if viking {
        root[ODATA_TYPE] = json!("#ServiceRoot.v1_13_0.ServiceRoot");
        root["Vendor"] = json!("AMI");
        root["Product"] = json!("AMI Redfish Server");
        root["RedfishVersion"] = json!("1.11.0");
    }
    root
}

fn viking_task(task_id: &str, state: &str, fields: Value) -> Value {
    json_merge([
        &json!({
            ODATA_ID: task_id,
            ODATA_TYPE: "#Task.v1_4_2.Task",
            "Id": "89",
            "Name": "Task 89",
            "TaskState": state
        }),
        &fields,
    ])
}
