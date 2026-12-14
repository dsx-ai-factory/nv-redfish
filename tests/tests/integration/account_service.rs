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

//! Integration tests of Account Service.

use std::error::Error as StdError;
use std::sync::Arc;
use std::time::Duration;

use nv_redfish::account::AccountCollection;
use nv_redfish::account::AccountService;
use nv_redfish::account::AccountServiceConfig;
use nv_redfish::account::AccountServiceUpdate;
use nv_redfish::account::AccountTypes;
use nv_redfish::account::ManagerAccountCreate;
use nv_redfish::account::ManagerAccountUpdate;
use nv_redfish::oem::dell::IdracVersion;
use nv_redfish::oem::hpe::account_service::{
    HpeAccountServiceUpdate, HpeAccountServiceUpdateExt as _,
};
use nv_redfish::oem::lenovo::account_service::LenovoAccountServiceUpdate;
use nv_redfish::oem::lenovo::account_service::LenovoAccountServiceUpdateExt as _;
use nv_redfish::schema::account_service::MfaBypassCreate;
use nv_redfish::schema::manager_account::SnmpUserInfoCreate;
use nv_redfish::ServiceRoot;
use nv_redfish_core::AsyncTask;
use nv_redfish_core::EntityTypeRef;
use nv_redfish_core::ModificationResponse;
use nv_redfish_core::NavProperty;
use nv_redfish_core::ODataId;
use nv_redfish_quirks::RootEvidence;
use nv_redfish_tests::json_merge;
use nv_redfish_tests::Bmc;
use nv_redfish_tests::Expect;
use nv_redfish_tests::ODATA_ID;
use nv_redfish_tests::ODATA_TYPE;

use serde_json::json;
use serde_json::Value as JsonValue;
use tokio::test;

const ACCOUNT_SERVICE_DATA_TYPE: &str = "#AccountService.v1_5_0.AccountService";
const ACCOUNTS_DATA_TYPE: &str = "#ManagerAccountCollection.ManagerAccountCollection";
const MANAGER_ACCOUNT_DATA_TYPE: &str = "#ManagerAccount.v1_3_0.ManagerAccount";

type TestResult<T> = Result<T, Box<dyn StdError>>;

#[test]
async fn account_request_debug_redacts_passwords() {
    const SECRET: &str = "debug-secret-sentinel";

    let create =
        ManagerAccountCreate::builder(SECRET.into(), "debug-user".into(), "Operator".into())
            .build();
    let create_debug = format!("{create:?}");
    assert!(!create_debug.contains(SECRET));
    assert!(create_debug.contains("password: \"<redacted>\""));
    assert!(create_debug.contains("user_name: \"debug-user\""));
    assert_eq!(
        serde_json::to_value(&create).expect("create request must serialize")["Password"],
        SECRET
    );

    let update = ManagerAccountUpdate::builder()
        .with_password(SECRET.into())
        .with_user_name("debug-user".into())
        .build();
    let update_debug = format!("{update:?}");
    assert!(!update_debug.contains(SECRET));
    assert!(update_debug.contains("oem: None"));
    assert!(update_debug.contains("password: Some(\"<redacted>\")"));
    assert!(update_debug.contains("user_name: Some(\"debug-user\")"));
    assert_eq!(
        serde_json::to_value(&update).expect("update request must serialize")["Password"],
        SECRET
    );

    // An unset optional write-only field remains None, while a supplied value is redacted above.
    let unset_update_debug = format!("{:?}", ManagerAccountUpdate::builder().build());
    assert!(unset_update_debug.contains("password: None"));
}

#[test]
async fn additional_properties_debug_is_fully_redacted() {
    const SECRET: &str = "oem-debug-secret-sentinel";

    let update = nv_redfish::schema::resource::OemUpdate {
        additional_properties: json!({ "Secret": SECRET }),
    };
    let debug = format!("{update:?}");
    assert!(!debug.contains(SECRET));
    assert!(debug.contains("additional_properties: \"<redacted>\""));
    assert_eq!(
        serde_json::to_value(&update).expect("OEM update must serialize")["Secret"],
        SECRET
    );
}

#[test]
async fn list_accounts() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let root_id = ODataId::service_root();
    let account_service = get_account_service(bmc.clone(), &root_id, "Contoso").await?;
    let maccount_id = format!("{}/Accounts/1", account_service.raw().odata_id());
    let accounts = get_account_collection(
        bmc.clone(),
        &account_service,
        json! {[{
            ODATA_ID: maccount_id,
            ODATA_TYPE: MANAGER_ACCOUNT_DATA_TYPE,
            "Id": "1",
            "Name": "User Account",
            "UserName": "Administrator",
            "RoleId": "AdministratorRole",
            "AccountTypes": []
        }]},
        true,
    )
    .await?;
    let accounts = accounts.all_accounts_data().await?;
    assert_eq!(accounts.len(), 1);
    let account = accounts.first().unwrap().raw();
    assert_eq!(account.user_name, Some("Administrator".into()));
    assert_eq!(account.role_id, Some("AdministratorRole".into()));
    assert_eq!(account.name, "User Account");
    assert_eq!(account.id, "1");
    Ok(())
}

#[test]
async fn list_hpe_accounts() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let root_id = ODataId::service_root();
    let account_service = get_account_service(bmc.clone(), &root_id, "HPE").await?;
    let maccount_id = format!("{}/Accounts/1", account_service.raw().odata_id());
    let accounts = get_account_collection(
        bmc.clone(),
        &account_service,
        json! {[{
            ODATA_ID: maccount_id,
            ODATA_TYPE: MANAGER_ACCOUNT_DATA_TYPE,
            "Id": "1",
            "Name": "User Account",
            "UserName": "Administrator",
            "RoleId": "AdministratorRole",
        }]},
        true,
    )
    .await?;
    let accounts = accounts.all_accounts_data().await?;
    assert_eq!(accounts.len(), 1);
    let account = accounts.first().unwrap().raw();
    assert_eq!(account.user_name, Some("Administrator".into()));
    assert_eq!(account.account_types, Some(vec![AccountTypes::Redfish]));
    Ok(())
}

#[test]
async fn list_no_patch_accounts() -> Result<(), Box<dyn StdError>> {
    let bmc = Arc::new(Bmc::default());
    let root_id = ODataId::service_root();
    let account_service = get_account_service(bmc.clone(), &root_id, "Contoso").await?;
    let maccount_id = format!("{}/Accounts/1", account_service.raw().odata_id());
    assert!(get_account_collection(
        bmc.clone(),
        &account_service,
        json! {[{
            ODATA_ID: maccount_id,
            ODATA_TYPE: MANAGER_ACCOUNT_DATA_TYPE,
            "Id": "1",
            "Name": "User Account",
            "UserName": "Administrator",
            "RoleId": "AdministratorRole",
        }]},
        true,
    )
    .await
    .is_err());
    Ok(())
}

#[test]
async fn dpu_account_service_links_incomplete_certificate_collection() -> TestResult<()> {
    // BlueField-3 BMC 3.4.1 inlines this collection without its required `Name`.
    let payload = json!({
        ODATA_ID: "/redfish/v1/AccountService",
        ODATA_TYPE: "#AccountService.v1_15_0.AccountService",
        "AccountLockoutDuration": 600,
        "AccountLockoutThreshold": 10,
        "Accounts": { ODATA_ID: "/redfish/v1/AccountService/Accounts" },
        "Description": "Account Service",
        "HTTPBasicAuth": "Enabled",
        "Id": "AccountService",
        "LDAP": {
            "Certificates": { ODATA_ID: "/redfish/v1/AccountService/LDAP/Certificates" }
        },
        "MaxPasswordLength": 64,
        "MinPasswordLength": 12,
        "MultiFactorAuth": {
            "ClientCertificate": {
                "CertificateMappingAttribute": "CommonName",
                "Certificates": {
                    ODATA_ID: "/redfish/v1/AccountService/MultiFactorAuth/ClientCertificate/Certificates",
                    ODATA_TYPE: "#CertificateCollection.CertificateCollection",
                    "Members": [{
                        ODATA_ID: "/redfish/v1/AccountService/MultiFactorAuth/ClientCertificate/Certificates/1"
                    }],
                    "Members@odata.count": 1
                },
                "Enabled": true,
                "RespondToUnauthenticatedClients": true
            }
        },
        "Name": "Account Service",
        "Roles": { ODATA_ID: "/redfish/v1/AccountService/Roles" },
        "ServiceEnabled": true
    });

    let bmc = Arc::new(Bmc::default());
    let root = account_service_root(&bmc, "Nvidia", "BlueField-3 DPU").await?;
    bmc.expect(Expect::get("/redfish/v1/AccountService", payload.clone()));
    let service = root
        .account_service(AccountServiceConfig::standard())
        .await?
        .expect("AccountService is advertised");
    let raw = service.raw();
    let certificates = raw
        .multi_factor_auth
        .as_ref()
        .and_then(Option::as_ref)
        .and_then(|mfa| mfa.client_certificate.as_ref())
        .and_then(Option::as_ref)
        .and_then(|client| client.certificates.as_ref())
        .expect("client certificates are linked");
    assert!(matches!(certificates, NavProperty::Reference(_)));

    // Without the DPU quirk the incomplete collection fails to parse.
    let bmc = Arc::new(Bmc::default());
    let root = account_service_root(&bmc, "Contoso", "Server").await?;
    bmc.expect(Expect::get("/redfish/v1/AccountService", payload));
    assert!(root
        .account_service(AccountServiceConfig::standard())
        .await
        .is_err());

    Ok(())
}

async fn account_service_root(
    bmc: &Arc<Bmc>,
    vendor: &str,
    product: &str,
) -> TestResult<ServiceRoot<Bmc>> {
    let root_id = ODataId::service_root();
    bmc.expect(Expect::get(
        &root_id,
        json!({
            ODATA_ID: &root_id,
            ODATA_TYPE: "#ServiceRoot.v1_15_0.ServiceRoot",
            "Id": "RootService",
            "Name": "Root Service",
            "Vendor": vendor,
            "Product": product,
            "AccountService": { ODATA_ID: "/redfish/v1/AccountService" },
            "Links": {
                "Sessions": { ODATA_ID: "/redfish/v1/SessionService/Sessions" }
            }
        }),
    ));
    Ok(ServiceRoot::new(bmc.clone()).await?)
}

async fn get_account_service(
    bmc: Arc<Bmc>,
    root_id: &ODataId,
    vendor: &str,
) -> Result<AccountService<Bmc>, Box<dyn StdError>> {
    get_account_service_with_config(bmc, root_id, vendor, AccountServiceConfig::standard()).await
}

async fn get_account_service_with_config(
    bmc: Arc<Bmc>,
    root_id: &ODataId,
    vendor: &str,
    config: AccountServiceConfig,
) -> Result<AccountService<Bmc>, Box<dyn StdError>> {
    let account_service_id = format!("{root_id}/AccountService");
    let data_type = "#ServiceRoot.v1_13_0.ServiceRoot";

    bmc.expect(Expect::get(
        root_id,
        json!({
            ODATA_ID: &root_id,
            ODATA_TYPE: &data_type,
            "Id": "RootService",
            "Name": "RootService",
            "ProtocolFeaturesSupported": {
                "ExpandQuery": {
                    "NoLinks": true
                }
            },
            "AccountService": {
                ODATA_ID: &account_service_id,
            },
            "Vendor": vendor,
            "Links": {
                "Sessions": {
                    ODATA_ID: format!("{root_id}/SessionService/Sessions"),
                }
            },
        }),
    ));
    let service_root = ServiceRoot::new(bmc.clone()).await?;

    let accounts_id = format!("{account_service_id}/Accounts");
    bmc.expect(Expect::get(
        &account_service_id,
        json!({
            ODATA_ID: &account_service_id,
            ODATA_TYPE: &ACCOUNT_SERVICE_DATA_TYPE,
            "@odata.etag": "W/\"account-service\"",
            "Id": "AccountService",
            "Name": "AccountService",
            "Accounts": {
                ODATA_ID: &accounts_id,
            },
        }),
    ));
    Ok(service_root.account_service(config).await?.unwrap())
}

// Lenovo HS350X V3 AMI firmware fills unconfigured LDAP arrays with nulls.
#[test]
async fn account_service_accepts_null_entries_in_ldap_arrays() -> TestResult<()> {
    let bmc = Arc::new(Bmc::default());
    let root_id = ODataId::service_root();
    let account_service_id = format!("{root_id}/AccountService");
    bmc.expect(Expect::get(
        &root_id,
        json!({
            ODATA_ID: &root_id,
            ODATA_TYPE: "#ServiceRoot.v1_13_0.ServiceRoot",
            "Id": "RootService",
            "Name": "RootService",
            "AccountService": { ODATA_ID: &account_service_id },
            "Vendor": "Lenovo",
            "Oem": { "Ami": {} },
            "Links": {
                "Sessions": { ODATA_ID: format!("{root_id}/SessionService/Sessions") }
            },
        }),
    ));
    let service_root = ServiceRoot::new(bmc.clone()).await?;
    bmc.expect(Expect::get(
        &account_service_id,
        json!({
            ODATA_ID: &account_service_id,
            ODATA_TYPE: ACCOUNT_SERVICE_DATA_TYPE,
            "Id": "AccountService",
            "Name": "AccountService",
            "Accounts": { ODATA_ID: format!("{account_service_id}/Accounts") },
            "LDAP": {
                "LDAPService": {
                    "SearchSettings": {
                        "BaseDistinguishedNames": [null],
                        "UsernameAttribute": null
                    }
                },
                "RemoteRoleMapping": [null, null],
                "ServiceAddresses": [null],
                "ServiceEnabled": false
            },
        }),
    ));

    let account_service = service_root
        .account_service(AccountServiceConfig::standard())
        .await?
        .unwrap();
    let raw = account_service.raw();
    let ldap = raw.ldap.as_ref().unwrap();
    assert_eq!(ldap.service_addresses, Some(Some(vec![None])));
    let search_settings = ldap
        .ldap_service
        .as_ref()
        .and_then(|service| service.search_settings.as_ref())
        .unwrap();
    assert_eq!(
        search_settings.base_distinguished_names,
        Some(Some(vec![None]))
    );
    Ok(())
}

#[test]
async fn update_accepted_without_task_is_empty_only_on_supermicro() -> TestResult<()> {
    for (vendor, empty) in [("Supermicro", true), ("Dell", false)] {
        let bmc = Arc::new(Bmc::default());
        let root_id = ODataId::service_root();
        let service_id = format!("{root_id}/AccountService");
        bmc.expect(Expect::get(
            &root_id,
            json!({
                ODATA_ID: &root_id,
                ODATA_TYPE: "#ServiceRoot.v1_13_0.ServiceRoot",
                "Id": "RootService",
                "Name": "RootService",
                "Vendor": vendor,
                "AccountService": { ODATA_ID: &service_id },
                "Links": {
                    "Sessions": { ODATA_ID: format!("{root_id}/SessionService/Sessions") }
                },
            }),
        ));
        let service_root = ServiceRoot::new(bmc.clone()).await?;
        bmc.expect(Expect::get(
            &service_id,
            json!({
                ODATA_ID: &service_id,
                ODATA_TYPE: ACCOUNT_SERVICE_DATA_TYPE,
                "@odata.etag": "\"1\"",
                "Id": "AccountService",
                "Name": "AccountService",
            }),
        ));
        let account_service = service_root
            .account_service(AccountServiceConfig::standard())
            .await?
            .ok_or("missing account service")?;

        bmc.expect(Expect::update_status(
            &service_id,
            json!({ "AccountLockoutThreshold": 0 }),
            202,
        ));
        let response = account_service
            .update(
                &AccountServiceUpdate::builder()
                    .with_account_lockout_threshold(0)
                    .build(),
            )
            .await;
        assert_eq!(
            matches!(response, Ok(ModificationResponse::Empty)),
            empty,
            "{vendor}"
        );
    }
    Ok(())
}

#[test]
async fn update_sends_wildcard_if_match_on_ami_firmware() -> TestResult<()> {
    let etag = "\"account-service-1\"";
    for (name, root_fields, expected_etag) in [
        (
            "AMI",
            json!({ "Vendor": "AMI", "RedfishVersion": "1.15.0" }),
            None,
        ),
        (
            "AMI Viking",
            json!({ "Vendor": "AMI", "RedfishVersion": "1.11.0" }),
            None,
        ),
        (
            "AMI GB300",
            json!({ "Vendor": "AMI", "Oem": { "Ami": { "RtpVersion": "13.09.1" } } }),
            None,
        ),
        (
            "Lenovo AMI",
            json!({ "Vendor": "Lenovo", "Oem": { "Ami": {} } }),
            None,
        ),
        ("Lenovo XCC", json!({ "Vendor": "Lenovo" }), Some(etag)),
        ("Dell", json!({ "Vendor": "Dell" }), Some(etag)),
    ] {
        let bmc = Arc::new(Bmc::default());
        let root_id = ODataId::service_root();
        let service_id = format!("{root_id}/AccountService");
        bmc.expect(Expect::get(
            &root_id,
            json_merge([
                &json!({
                    ODATA_ID: &root_id,
                    ODATA_TYPE: "#ServiceRoot.v1_13_0.ServiceRoot",
                    "Id": "RootService",
                    "Name": "RootService",
                    "AccountService": { ODATA_ID: &service_id },
                    "Links": {
                        "Sessions": { ODATA_ID: format!("{root_id}/SessionService/Sessions") }
                    },
                }),
                &root_fields,
            ]),
        ));
        let service_root = ServiceRoot::new(bmc.clone()).await?;
        let service = json!({
            ODATA_ID: &service_id,
            ODATA_TYPE: ACCOUNT_SERVICE_DATA_TYPE,
            "@odata.etag": etag,
            "Id": "AccountService",
            "Name": "AccountService",
        });
        bmc.expect(Expect::get(&service_id, &service));
        let account_service = service_root
            .account_service(AccountServiceConfig::standard())
            .await?
            .ok_or("missing account service")?;

        let update = AccountServiceUpdate::builder()
            .with_account_lockout_threshold(0)
            .build();
        bmc.expect(Expect::update_with_etag(
            &service_id,
            expected_etag,
            json!({ "AccountLockoutThreshold": 0 }),
            &service,
        ));
        let response = account_service
            .update(&update)
            .await
            .map_err(|error| format!("{name}: {error}"))?;
        assert!(
            matches!(response, ModificationResponse::Entity(_)),
            "{name}"
        );
    }
    Ok(())
}

#[test]
async fn update_account_service_preserves_uri_config_and_read_patch() -> TestResult<()> {
    let bmc = Arc::new(Bmc::default());
    let root_id = ODataId::service_root();
    let account_service = get_account_service(bmc.clone(), &root_id, "HPE").await?;
    let service_id = account_service.raw().odata_id().to_string();
    let accounts_id = format!("{service_id}/Accounts");
    let update = AccountServiceUpdate::builder()
        .with_account_lockout_threshold(5)
        .build();

    bmc.expect(Expect::update(
        &service_id,
        serde_json::to_value(&update)?,
        json!({
            ODATA_ID: &service_id,
            ODATA_TYPE: ACCOUNT_SERVICE_DATA_TYPE,
            "Id": "AccountService",
            "Name": "AccountService",
            "AccountLockoutThreshold": 5,
            "Accounts": { ODATA_ID: &accounts_id }
        }),
    ));

    let updated = into_entity(account_service.update(&update).await?);
    assert_eq!(updated.raw().account_lockout_threshold, Some(Some(5)));

    bmc.expect(Expect::expand(
        &accounts_id,
        json!({
            ODATA_ID: &accounts_id,
            ODATA_TYPE: ACCOUNTS_DATA_TYPE,
            "Name": "User Accounts",
            "Members": [{
                ODATA_ID: format!("{accounts_id}/1"),
                ODATA_TYPE: MANAGER_ACCOUNT_DATA_TYPE,
                "Id": "1",
                "Name": "User Account",
                "UserName": "patched-user"
            }]
        }),
    ));

    let accounts = updated
        .accounts()
        .await?
        .ok_or("accounts collection missing")?;
    let account = accounts
        .all_accounts_data()
        .await?
        .into_iter()
        .next()
        .ok_or("account missing")?;
    assert_eq!(
        account.raw().account_types,
        Some(vec![AccountTypes::Redfish])
    );

    Ok(())
}

#[test]
async fn update_lenovo_account_policy_uses_typed_oem_payload() -> TestResult<()> {
    let bmc = Arc::new(Bmc::default());
    let root_id = ODataId::service_root();
    let account_service = get_account_service(bmc.clone(), &root_id, "Lenovo").await?;
    let service_id = account_service.raw().odata_id().to_string();
    let accounts_id = format!("{service_id}/Accounts");
    let update = lenovo_account_policy_update()?;
    let request = json!({
        "AccountLockoutThreshold": 0,
        "AccountLockoutDuration": 60,
        "Oem": {
            "OtherVendor": { "Keep": true },
            "Lenovo": {
                "PasswordExpirationPeriodDays": 0,
                "PasswordChangeOnFirstAccess": false,
                "MinimumPasswordChangeIntervalHours": 0,
                "MinimumPasswordReuseCycle": 0,
                "PasswordExpirationWarningPeriod": 0
            }
        }
    });
    bmc.expect(Expect::update(
        &service_id,
        &request,
        json!({
            ODATA_ID: &service_id,
            ODATA_TYPE: ACCOUNT_SERVICE_DATA_TYPE,
            "Id": "AccountService",
            "Name": "AccountService",
            "Accounts": { ODATA_ID: &accounts_id }
        }),
    ));

    let ModificationResponse::Entity(updated) = account_service.update(&update).await? else {
        return Err("expected updated account service".into());
    };
    bmc.expect(Expect::update_empty(&service_id, &request));
    assert_empty(updated.update(&update).await?);
    Ok(())
}

#[test]
async fn update_hpe_account_policy_composes_standard_and_oem_payloads() -> TestResult<()> {
    let bmc = Arc::new(Bmc::default());
    let root_id = ODataId::service_root();
    let account_service = get_account_service(bmc.clone(), &root_id, "HPE").await?;
    let service_id = account_service.raw().odata_id().to_string();
    let accounts_id = format!("{service_id}/Accounts");
    let hpe_update = HpeAccountServiceUpdate::builder()
        .with_auth_failure_delay_time_seconds(2)
        .with_auth_failure_logging_threshold(0)
        .with_auth_failures_before_delay(0)
        .with_enforce_password_complexity(false)
        .build();
    let update = AccountServiceUpdate::builder()
        .with_account_lockout_threshold(0)
        .with_min_password_length(8)
        .with_oem(nv_redfish::schema::resource::OemUpdate {
            additional_properties: json!({ "OtherVendor": { "Keep": true } }),
        })
        .build()
        .with_oem_hpe(hpe_update)?;
    let request = json!({
        "AccountLockoutThreshold": 0,
        "MinPasswordLength": 8,
        "Oem": {
            "OtherVendor": { "Keep": true },
            "Hpe": {
                "AuthFailureDelayTimeSeconds": 2,
                "AuthFailureLoggingThreshold": 0,
                "AuthFailuresBeforeDelay": 0,
                "EnforcePasswordComplexity": false
            }
        }
    });
    bmc.expect(Expect::update(
        &service_id,
        &request,
        json!({
            ODATA_ID: &service_id,
            ODATA_TYPE: ACCOUNT_SERVICE_DATA_TYPE,
            "@odata.etag": "W/\"account-service-2\"",
            "Id": "AccountService",
            "Name": "AccountService",
            "Accounts": { ODATA_ID: &accounts_id }
        }),
    ));

    let ModificationResponse::Entity(updated) = account_service.update(&update).await? else {
        return Err("expected updated account service".into());
    };
    bmc.expect(Expect::update_empty(&service_id, &request));
    assert_empty(updated.update(&update).await?);
    Ok(())
}

#[test]
async fn hpe_account_policy_rejects_malformed_existing_oem_payload() {
    let update = AccountServiceUpdate::builder()
        .with_oem(nv_redfish::schema::resource::OemUpdate {
            additional_properties: json!("not-an-object"),
        })
        .build();
    let hpe = HpeAccountServiceUpdate::builder()
        .with_auth_failure_logging_threshold(0)
        .build();

    assert!(update.with_oem_hpe(hpe).is_err());
}

fn lenovo_account_policy_update() -> Result<AccountServiceUpdate, serde_json::Error> {
    let lenovo_update = LenovoAccountServiceUpdate::builder()
        .with_password_expiration_period_days(0)
        .with_password_change_on_first_access(false)
        .with_minimum_password_change_interval_hours(0)
        .with_minimum_password_reuse_cycle(0)
        .with_password_expiration_warning_period(0)
        .build();
    AccountServiceUpdate::builder()
        .with_account_lockout_threshold(0)
        .with_account_lockout_duration(60)
        .with_oem(nv_redfish::schema::resource::OemUpdate {
            additional_properties: json!({ "OtherVendor": { "Keep": true } }),
        })
        .build()
        .with_oem_lenovo(lenovo_update)
}

async fn get_account_collection(
    bmc: Arc<Bmc>,
    account_service: &AccountService<Bmc>,
    members: JsonValue,
    is_expand: bool,
) -> Result<AccountCollection<Bmc>, Box<dyn StdError>> {
    let accounts_id = format!("{}/Accounts", account_service.raw().odata_id());
    let (members, size) = if is_expand {
        (members, 0)
    } else {
        let members = members
            .as_array()
            .ok_or::<Box<dyn StdError>>("members argument has to be array".into())?
            .into_iter()
            .map(|item| {
                item.as_object()
                    .ok_or::<Box<dyn StdError>>("items have to be objects".into())?
                    .get(ODATA_ID)
                    .ok_or::<Box<dyn StdError>>("object has to have @odata.id member".into())
                    .map(|i| json!({ ODATA_ID: i }))
            })
            .collect::<Result<Vec<JsonValue>, _>>()?;
        let size = members.len();
        (members.into(), size)
    };
    if is_expand {
        bmc.expect(Expect::expand(
            &accounts_id,
            json!({
                ODATA_ID: &accounts_id,
                ODATA_TYPE: &ACCOUNTS_DATA_TYPE,
                "Name": "User Accounts",
                "Members": members,
            }),
        ));
    } else {
        bmc.expect(Expect::get(
            &accounts_id,
            json!({
                ODATA_ID: &accounts_id,
                ODATA_TYPE: &ACCOUNTS_DATA_TYPE,
                "Name": "User Accounts",
                "Members": members,
                "Members@odata.count": size,
            }),
        ));
    }
    Ok(account_service.accounts().await.map(Option::unwrap)?)
}

fn slot_member(
    accounts_id: &str,
    id: u32,
    enabled: bool,
    user_name: &str,
    etag: Option<&str>,
) -> JsonValue {
    let mut member = json!({
        ODATA_ID: format!("{accounts_id}/{id}"),
        ODATA_TYPE: MANAGER_ACCOUNT_DATA_TYPE,
        "Id": id.to_string(),
        "Name": "User Account",
        "Enabled": enabled,
        "AccountTypes": [],
        "UserName": user_name,
    });
    if let Some(etag) = etag {
        member["@odata.etag"] = JsonValue::String(etag.to_string());
    }
    member
}

async fn account_fixture(
    vendor: &str,
    slots: &[(u32, bool, &str)],
) -> TestResult<(Arc<Bmc>, String, AccountCollection<Bmc>)> {
    account_fixture_with_config(vendor, slots, AccountServiceConfig::standard()).await
}

async fn slot_account_fixture(
    slots: &[(u32, bool, &str)],
) -> TestResult<(Arc<Bmc>, String, AccountCollection<Bmc>)> {
    idrac_account_fixture(IdracVersion::IDRAC9, slots).await
}

async fn idrac_account_fixture(
    version: IdracVersion,
    slots: &[(u32, bool, &str)],
) -> TestResult<(Arc<Bmc>, String, AccountCollection<Bmc>)> {
    account_fixture_with_config("Dell", slots, version.account_service_config()).await
}

async fn account_fixture_with_config(
    vendor: &str,
    slots: &[(u32, bool, &str)],
    config: AccountServiceConfig,
) -> TestResult<(Arc<Bmc>, String, AccountCollection<Bmc>)> {
    let is_dell = RootEvidence::from_root(&json!({ "Vendor": vendor })).vendor_is("Dell");
    let bmc = Arc::new(Bmc::default());
    let root_id = ODataId::service_root();
    let account_service =
        get_account_service_with_config(bmc.clone(), &root_id, vendor, config).await?;
    let accounts_id = format!("{}/Accounts", account_service.raw().odata_id());

    let members = if is_dell {
        JsonValue::Array(
            slots
                .iter()
                .map(|&(id, _enabled, _user_name)| json!({ODATA_ID: format!("{accounts_id}/{id}")}))
                .collect(),
        )
    } else {
        JsonValue::Array(
            slots
                .iter()
                .map(|&(id, enabled, user_name)| {
                    slot_member(&accounts_id, id, enabled, user_name, None)
                })
                .collect(),
        )
    };

    if is_dell {
        bmc.expect(Expect::get(
            &accounts_id,
            json!({
                ODATA_ID: &accounts_id,
                ODATA_TYPE: &ACCOUNTS_DATA_TYPE,
                "Name": "User Accounts",
                "Members": members,
                "Members@odata.count": slots.len(),
            }),
        ));
        for &(id, enabled, user_name) in slots {
            bmc.expect(Expect::get(
                format!("{accounts_id}/{id}"),
                slot_member(&accounts_id, id, enabled, user_name, None),
            ));
        }
    } else {
        bmc.expect(Expect::expand(
            &accounts_id,
            json!({
                ODATA_ID: &accounts_id,
                ODATA_TYPE: &ACCOUNTS_DATA_TYPE,
                "Name": "User Accounts",
                "Members": members,
            }),
        ));
    }
    let accounts = account_service
        .accounts()
        .await?
        .ok_or("accounts collection missing")?;

    Ok((bmc, accounts_id, accounts))
}

fn async_task(location: &str, retry_after_secs: u64) -> AsyncTask {
    AsyncTask {
        location: ODataId::from(location.to_string()).into(),
        retry_after: Some(Duration::from_secs(retry_after_secs)),
        task: None,
    }
}

fn create_request(user_name: &str) -> ManagerAccountCreate {
    ManagerAccountCreate::builder("password".into(), user_name.to_string(), "Operator".into())
        .build()
}

fn slot_update() -> ManagerAccountUpdate {
    ManagerAccountUpdate::builder()
        .with_user_name("user".into())
        .with_password("password".into())
        .with_role_id("Operator".into())
        .with_enabled(true)
        .build()
}

fn assert_task<T>(response: ModificationResponse<T>, location: &str, retry_after_secs: u64) {
    let ModificationResponse::Task(task) = response else {
        panic!("expected an asynchronous task response");
    };

    assert_eq!(task.location.0.to_string(), location);

    assert_eq!(
        task.retry_after,
        Some(Duration::from_secs(retry_after_secs))
    );
}

fn assert_empty<T>(response: ModificationResponse<T>) {
    assert!(matches!(response, ModificationResponse::Empty));
}

fn into_entity<T>(response: ModificationResponse<T>) -> T {
    let ModificationResponse::Entity(entity) = response else {
        panic!("expected an entity response");
    };

    entity
}

// Create account (standard vendor): request includes required fields, response
// provides `AccountTypes: []` without patching.
#[test]
async fn create_account_standard_preserves_all_response_variants() -> TestResult<()> {
    let (bmc, accounts_id, accounts) = account_fixture("Contoso", &[]).await?;
    let create_req = create_request("user");
    let create_json = serde_json::to_value(&create_req).unwrap();

    bmc.expect(Expect::create(
        &accounts_id,
        create_json,
        json!({
            ODATA_ID: format!("{accounts_id}/1"),
            ODATA_TYPE: MANAGER_ACCOUNT_DATA_TYPE,
            "Id": "1",
            "Name": "User Account",
            "UserName": "user",
            "RoleId": "Operator",
            "AccountTypes": []
        }),
    ));

    let account = into_entity(accounts.create_account(create_req).await?).raw();

    assert_eq!(account.user_name, Some("user".into()));
    assert_eq!(account.role_id, Some("Operator".into()));
    assert_eq!(account.id, "1");
    assert_eq!(account.name, "User Account");
    assert!(account.account_types.as_ref().is_some_and(Vec::is_empty));

    let task_id = "/redfish/v1/TaskService/Tasks/42";
    let create_req = create_request("task-user");
    let create_json = serde_json::to_value(&create_req).unwrap();

    bmc.expect(Expect::create_task(
        &accounts_id,
        create_json,
        async_task(task_id, 7),
    ));

    assert_task(accounts.create_account(create_req).await?, task_id, 7);

    let create_req = create_request("empty-user");
    let create_json = serde_json::to_value(&create_req).unwrap();

    bmc.expect(Expect::create_empty(&accounts_id, create_json));

    assert_empty(accounts.create_account(create_req).await?);

    Ok(())
}

#[test]
async fn dell_standard_collection_uses_post_and_resource_delete() -> TestResult<()> {
    let (bmc, accounts_id, accounts) = idrac_account_fixture(IdracVersion::IDRAC10, &[]).await?;
    let account_id = format!("{accounts_id}/3");
    let create = create_request("user");

    bmc.expect(Expect::create(
        &accounts_id,
        serde_json::to_value(&create)?,
        json!({
            ODATA_ID: &account_id,
            ODATA_TYPE: MANAGER_ACCOUNT_DATA_TYPE,
            "Id": "3",
            "Name": "User Account",
            "UserName": "user",
            "RoleId": "Operator",
            "Enabled": true,
            "AccountTypes": []
        }),
    ));
    let account = into_entity(accounts.create_account(create).await?);

    bmc.expect(Expect::delete(&account_id));
    assert_empty(account.delete().await?);

    Ok(())
}

// Create account (HPE-like vendor): response omits `AccountTypes`, expect
// defaulting to `[Redfish]` by the compatibility layer's repair.
#[test]
async fn create_account_hpe_patched() -> TestResult<()> {
    let (bmc, accounts_id, accounts) = account_fixture("HPE", &[]).await?;
    let create_req = create_request("user");
    let create_json = serde_json::to_value(&create_req).unwrap();

    bmc.expect(Expect::create(
        &accounts_id,
        create_json,
        json!({
            ODATA_ID: format!("{accounts_id}/1"),
            ODATA_TYPE: MANAGER_ACCOUNT_DATA_TYPE,
            "Id": "1",
            "Name": "User Account",
            "UserName": "user",
            "RoleId": "Operator"
        }),
    ));

    let account = into_entity(accounts.create_account(create_req).await?).raw();

    assert_eq!(account.user_name, Some("user".into()));
    assert_eq!(account.account_types, Some(vec![AccountTypes::Redfish]));

    Ok(())
}

// Create account in fixed slots: choose the lowest disabled slot in 3..=16.
#[test]
async fn create_account_dell_slot_defined_first_available() -> TestResult<()> {
    let (bmc, accounts_id, accounts) = slot_account_fixture(&[
        (1, true, "root"),
        (2, false, ""),
        (3, false, ""),
        (4, false, ""),
    ])
    .await?;

    let update_req = slot_update();
    let update_json = serde_json::to_value(&update_req).unwrap();
    let account_id = format!("{accounts_id}/3");
    let etag = "slot-3-v1";

    bmc.expect(Expect::get(
        &account_id,
        slot_member(&accounts_id, 3, false, "", Some(etag)),
    ));

    bmc.expect(Expect::update(
        &account_id,
        update_json,
        json_merge([
            &slot_member(&accounts_id, 3, true, "user", None),
            &json! {{"RoleId": "Operator"}},
        ]),
    ));

    let account = into_entity(accounts.create_account(create_request("user")).await?).raw();

    assert_eq!(account.id, "3");
    assert_eq!(account.user_name, Some("user".into()));
    assert_eq!(account.role_id, Some("Operator".into()));
    assert_eq!(account.enabled, Some(true));

    Ok(())
}

#[test]
async fn create_account_slot_defined_preserves_nested_writable_values() -> TestResult<()> {
    let (bmc, accounts_id, accounts) = slot_account_fixture(&[(3, false, "")]).await?;
    let account_id = format!("{accounts_id}/3");
    bmc.expect(Expect::get(
        &account_id,
        slot_member(&accounts_id, 3, false, "", Some("slot-3-v1")),
    ));
    bmc.expect(Expect::update_empty(
        &account_id,
        json!({
            "UserName": "user",
            "Password": "password",
            "RoleId": "Operator",
            "Enabled": true,
            "SNMP": { "AuthenticationKey": "auth-key", "EncryptionKey": "encryption-key" },
            "MFABypass": { "BypassTypes": [] },
        }),
    ));
    let create = create_request("user")
        .with_snmp(
            SnmpUserInfoCreate::builder()
                .with_authentication_key("auth-key".into())
                .with_encryption_key("encryption-key".into())
                .with_authentication_key_set(true)
                .build(),
        )
        .with_mfa_bypass(MfaBypassCreate::builder().with_bypass_types(vec![]).build());
    assert_empty(accounts.create_account(create).await?);

    Ok(())
}

#[test]
async fn create_account_slot_defined_uses_lowest_in_range() -> TestResult<()> {
    let (bmc, accounts_id, accounts) =
        slot_account_fixture(&[(17, false, ""), (4, false, ""), (3, false, "")]).await?;
    let account_id = format!("{accounts_id}/3");

    bmc.expect(Expect::get(
        &account_id,
        slot_member(&accounts_id, 3, false, "", Some("slot-3-current")),
    ));
    bmc.expect(Expect::update(
        &account_id,
        serde_json::to_value(slot_update())?,
        json_merge([
            &slot_member(&accounts_id, 3, true, "user", None),
            &json!({ "RoleId": "Operator" }),
        ]),
    ));

    let account = into_entity(accounts.create_account(create_request("user")).await?);
    assert_eq!(account.raw().id, "3");

    Ok(())
}

#[test]
async fn create_account_slot_defined_rechecks_stale_candidate() -> TestResult<()> {
    let (bmc, accounts_id, accounts) =
        slot_account_fixture(&[(3, false, ""), (4, false, "")]).await?;
    let update_req = slot_update();
    let update_json = serde_json::to_value(&update_req).unwrap();
    let stale_account_id = format!("{accounts_id}/3");
    let available_account_id = format!("{accounts_id}/4");
    let etag = "slot-4-v1";

    bmc.expect(Expect::get(
        &stale_account_id,
        slot_member(&accounts_id, 3, true, "another-user", Some("slot-3-v2")),
    ));
    bmc.expect(Expect::get(
        &available_account_id,
        slot_member(&accounts_id, 4, false, "", Some(etag)),
    ));
    bmc.expect(Expect::update(
        &available_account_id,
        update_json,
        json_merge([
            &slot_member(&accounts_id, 4, true, "user", None),
            &json! {{ "RoleId": "Operator" }},
        ]),
    ));

    let account = into_entity(accounts.create_account(create_request("user")).await?).raw();

    assert_eq!(account.id, "4");
    assert_eq!(account.user_name.as_deref(), Some("user"));

    Ok(())
}

#[test]
async fn create_account_slot_defined_skips_response_parse_errors() -> TestResult<()> {
    let bmc = Arc::new(Bmc::default());
    let root_id = ODataId::service_root();

    let account_service = get_account_service_with_config(
        bmc.clone(),
        &root_id,
        "Dell",
        IdracVersion::IDRAC9.account_service_config(),
    )
    .await?;

    let accounts_id = format!("{}/Accounts", account_service.raw().odata_id());
    let unreadable_member_id = format!("{accounts_id}/3");
    let unreadable_candidate_id = format!("{accounts_id}/4");
    let available_account_id = format!("{accounts_id}/5");

    let accounts = get_account_collection(
        bmc.clone(),
        &account_service,
        json!([
            { ODATA_ID: &unreadable_member_id },
            slot_member(&accounts_id, 4, false, "", None),
            slot_member(&accounts_id, 5, false, "", None),
        ]),
        false,
    )
    .await?;

    bmc.expect(Expect::get(
        &unreadable_member_id,
        json!({ "malformed": true }),
    ));

    bmc.expect(Expect::get(
        format!("{accounts_id}/4"),
        slot_member(&accounts_id, 4, false, "", None),
    ));

    bmc.expect(Expect::get(
        format!("{accounts_id}/5"),
        slot_member(&accounts_id, 5, false, "", None),
    ));

    bmc.expect(Expect::get(
        &unreadable_candidate_id,
        json!({ "malformed": true }),
    ));

    bmc.expect(Expect::get(
        &available_account_id,
        slot_member(&accounts_id, 5, false, "", Some("slot-5-current")),
    ));

    bmc.expect(Expect::update(
        &available_account_id,
        serde_json::to_value(slot_update())?,
        json_merge([
            &slot_member(&accounts_id, 5, true, "user", None),
            &json!({ "RoleId": "Operator" }),
        ]),
    ));

    let account = into_entity(accounts.create_account(create_request("user")).await?);

    assert_eq!(account.raw().id, "5");

    Ok(())
}

#[test]
async fn create_account_slot_defined_skips_unclassified_refetch_errors() -> TestResult<()> {
    let (bmc, accounts_id, accounts) =
        slot_account_fixture(&[(3, false, ""), (4, false, "")]).await?;

    let available_account_id = format!("{accounts_id}/4");

    // The first expectation intentionally mismatches slot 3, producing an
    // unclassified backend error before slot 4 is retried successfully.
    bmc.expect(Expect::get(
        &available_account_id,
        slot_member(&accounts_id, 4, false, "", Some("slot-4-current")),
    ));

    bmc.expect(Expect::get(
        &available_account_id,
        slot_member(&accounts_id, 4, false, "", Some("slot-4-current")),
    ));

    bmc.expect(Expect::update(
        &available_account_id,
        serde_json::to_value(slot_update())?,
        json_merge([
            &slot_member(&accounts_id, 4, true, "user", None),
            &json!({ "RoleId": "Operator" }),
        ]),
    ));

    let account = into_entity(accounts.create_account(create_request("user")).await?);

    assert_eq!(account.raw().id, "4");

    Ok(())
}

#[test]
async fn create_account_slot_defined_requires_etag() -> TestResult<()> {
    let (bmc, accounts_id, accounts) = slot_account_fixture(&[(3, false, "")]).await?;
    let account_id = format!("{accounts_id}/3");

    bmc.expect(Expect::get(
        &account_id,
        slot_member(&accounts_id, 3, false, "", None),
    ));

    assert!(matches!(
        accounts.create_account(create_request("user")).await,
        Err(nv_redfish::Error::AccountSlotNotAvailable)
    ));

    Ok(())
}

#[test]
async fn create_account_slot_defined_preserves_async_task() -> TestResult<()> {
    let (bmc, accounts_id, accounts) =
        slot_account_fixture(&[(1, true, "root"), (3, false, "")]).await?;

    let update_req = slot_update();
    let update_json = serde_json::to_value(&update_req).unwrap();
    let account_id = format!("{accounts_id}/3");
    let task_id = "/redfish/v1/TaskService/Tasks/43";

    bmc.expect(Expect::get(
        &account_id,
        slot_member(&accounts_id, 3, false, "", Some("slot-3-v1")),
    ));

    bmc.expect(Expect::update_task(
        &account_id,
        update_json,
        async_task(task_id, 8),
    ));

    assert_task(
        accounts.create_account(create_request("user")).await?,
        task_id,
        8,
    );

    Ok(())
}

#[test]
async fn create_account_slot_defined_preserves_empty_response() -> TestResult<()> {
    let (bmc, accounts_id, accounts) = slot_account_fixture(&[(3, false, "")]).await?;
    let account_id = format!("{accounts_id}/3");

    bmc.expect(Expect::get(
        &account_id,
        slot_member(&accounts_id, 3, false, "", Some("slot-3-current")),
    ));
    bmc.expect(Expect::update_empty(
        &account_id,
        serde_json::to_value(slot_update())?,
    ));

    assert_empty(accounts.create_account(create_request("user")).await?);

    Ok(())
}

#[test]
async fn update_account_preserves_task_and_empty_responses() -> TestResult<()> {
    let (bmc, accounts_id, accounts) = account_fixture("Contoso", &[(1, true, "user")]).await?;
    let account = accounts
        .all_accounts_data()
        .await?
        .into_iter()
        .next()
        .ok_or("missing account")?;

    let account_id = format!("{accounts_id}/1");

    let update_req = ManagerAccountUpdate::builder()
        .with_password("new-password".into())
        .build();

    let update_json = serde_json::to_value(&update_req).unwrap();

    bmc.expect(Expect::update_empty(&account_id, update_json));

    assert_empty(account.update(&update_req).await?);

    let update_req = ManagerAccountUpdate::builder()
        .with_password("newer-password".into())
        .build();

    let update_json = serde_json::to_value(&update_req).unwrap();
    let task_id = "/redfish/v1/TaskService/Tasks/44";

    bmc.expect(Expect::update_task(
        &account_id,
        update_json,
        async_task(task_id, 9),
    ));

    assert_task(
        account.update_password("newer-password".into()).await?,
        task_id,
        9,
    );

    Ok(())
}

#[test]
async fn delete_account_preserves_task_and_empty_responses() -> TestResult<()> {
    let (bmc, _, accounts) =
        account_fixture("Contoso", &[(1, true, "first"), (2, true, "second")]).await?;

    let mut account_data = accounts.all_accounts_data().await?.into_iter();
    let task_account = account_data.next().ok_or("missing first account")?;
    let empty_account = account_data.next().ok_or("missing second account")?;
    let task_account_id = task_account.raw().odata_id().to_string();
    let empty_account_id = empty_account.raw().odata_id().to_string();
    let task_id = "/redfish/v1/TaskService/Tasks/45";

    bmc.expect(Expect::delete_task(
        task_account_id,
        async_task(task_id, 10),
    ));

    assert_task(task_account.delete().await?, task_id, 10);

    bmc.expect(Expect::delete(empty_account_id));

    assert_empty(empty_account.delete().await?);

    Ok(())
}

#[test]
async fn delete_preallocated_slot_disables_account() -> TestResult<()> {
    let (bmc, accounts_id, accounts) = slot_account_fixture(&[(3, true, "user")]).await?;
    let account = accounts
        .all_accounts_data()
        .await?
        .into_iter()
        .next()
        .ok_or("missing account")?;
    let account_id = format!("{accounts_id}/3");
    let disable = ManagerAccountUpdate::builder().with_enabled(false).build();

    bmc.expect(Expect::update(
        &account_id,
        serde_json::to_value(&disable)?,
        slot_member(&accounts_id, 3, false, "user", None),
    ));

    let deleted = into_entity(account.delete().await?);
    assert!(!deleted.is_enabled());

    Ok(())
}

#[test]
async fn delete_preallocated_slot_preserves_task_and_empty_responses() -> TestResult<()> {
    let (bmc, accounts_id, accounts) =
        slot_account_fixture(&[(3, true, "first"), (4, true, "second")]).await?;
    let mut account_data = accounts.all_accounts_data().await?.into_iter();
    let task_account = account_data.next().ok_or("missing first account")?;
    let empty_account = account_data.next().ok_or("missing second account")?;
    let disable = ManagerAccountUpdate::builder().with_enabled(false).build();
    let disable_json = serde_json::to_value(&disable)?;
    let task_id = "/redfish/v1/TaskService/Tasks/46";

    bmc.expect(Expect::update_task(
        format!("{accounts_id}/3"),
        &disable_json,
        async_task(task_id, 11),
    ));
    assert_task(task_account.delete().await?, task_id, 11);

    bmc.expect(Expect::update_empty(
        format!("{accounts_id}/4"),
        &disable_json,
    ));
    assert_empty(empty_account.delete().await?);

    Ok(())
}

// Create account in fixed slots: error when no disabled slot in 3..=16 is available.
#[test]
async fn create_account_dell_slot_defined_no_slot_available() -> TestResult<()> {
    let (_, _, accounts) = slot_account_fixture(&[
        (1, false, ""),
        (2, false, ""),
        (3, true, "root"),
        (4, true, "other"),
    ])
    .await?;

    assert!(accounts
        .create_account(create_request("user"))
        .await
        .is_err());

    Ok(())
}

// List accounts in fixed slots: disabled accounts are hidden.
#[test]
async fn list_dell_accounts_hide_disabled() -> TestResult<()> {
    let (_, _, accounts) =
        slot_account_fixture(&[(1, true, "root"), (3, false, ""), (4, true, "other")]).await?;

    let data = accounts.all_accounts_data().await?;
    let ids: Vec<_> = data
        .into_iter()
        .map(|a| a.raw().as_ref().id.clone())
        .collect();

    assert_eq!(ids, vec!["1", "4"]);

    Ok(())
}

/// An HPE account as iLO answers an update: without `AccountTypes`.
fn hpe_account_reply(accounts_id: &str) -> JsonValue {
    json!({
        ODATA_ID: format!("{accounts_id}/1"),
        ODATA_TYPE: MANAGER_ACCOUNT_DATA_TYPE,
        "Id": "1",
        "Name": "User Account",
        "Enabled": true,
        "UserName": "user",
        "RoleId": "Operator",
    })
}

// Update account (HPE-like vendor): the reply omits `AccountTypes`, which
// the compatibility layer's repair supplies; the account is not read back.
#[test]
async fn update_account_hpe_repairs_the_reply() -> TestResult<()> {
    let (bmc, accounts_id, accounts) = account_fixture("HPE", &[(1, true, "user")]).await?;
    let account = accounts
        .all_accounts_data()
        .await?
        .into_iter()
        .next()
        .ok_or("account missing")?;
    let account_id = format!("{accounts_id}/1");
    let update = ManagerAccountUpdate::builder()
        .with_role_id("Operator".into())
        .build();

    // The expanded account has no ETag, so it is read for one first.
    bmc.expect(Expect::get(
        &account_id,
        json!({ ODATA_ID: &account_id, "@odata.etag": "W/\"account-1\"" }),
    ));
    bmc.expect(Expect::update(
        &account_id,
        serde_json::to_value(&update)?,
        hpe_account_reply(&accounts_id),
    ));

    let updated = into_entity(account.update(&update).await?).raw();
    assert_eq!(updated.account_types, Some(vec![AccountTypes::Redfish]));
    assert_eq!(updated.role_id, Some("Operator".into()));
    Ok(())
}
