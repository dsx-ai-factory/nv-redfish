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

//! The repair table: the document quirks as rewrites, applied by
//! [`CompatBmc`](crate::CompatBmc) to every document it reads. The crate
//! documentation describes the context-dependent repair in `nv-redfish`.
//!
//! A rule names each type it applies to as a
//! [`Match::Type`](crate::Match::Type) does — `Chassis` for
//! `#Chassis.v1_22_0.Chassis` in any version, and not for another type of
//! the schema, such as `#Chassis.v1_22_0.Links` — the quirk that enables it
//! on the classified platform, and the rewrite. The rules for one type
//! apply in table order.
//!
//! A rule is scoped by document type, not by the route the document was
//! fetched through: a repair for `SoftwareInventory` reaches a firmware
//! inventory member and a software inventory member alike.

use std::mem;
use std::sync::Arc;

use nv_redfish_core::Repair;
use serde_json::Map;
use serde_json::Value;

use crate::fixes;
use crate::BmcQuirks;

/// One document repair.
struct Rule {
    /// The types the rule applies to, matched by [`TypeName::is_named`].
    resource_types: &'static [&'static str],
    /// The quirk that enables it on the classified platform.
    enabled: fn(&BmcQuirks) -> bool,
    fix: fn(Value) -> Value,
}

const RULES: &[Rule] = &[
    Rule {
        resource_types: &[
            "BootOptionCollection",
            "ChassisCollection",
            "ComputerSystemCollection",
            "ManagerAccountCollection",
            "ManagerCollection",
            "PowerSupplyCollection",
            "SoftwareInventoryCollection",
            "StorageCollection",
        ],
        enabled: BmcQuirks::bug_nullable_members,
        fix: fixes::normalize_null_collection_members,
    },
    Rule {
        resource_types: &["UpdateService"],
        enabled: BmcQuirks::bug_missing_update_service_name_field,
        fix: fixes::add_default_update_service_name,
    },
    Rule {
        resource_types: &["UpdateService"],
        enabled: BmcQuirks::bug_unadvertised_multipart_http_push_uri,
        fix: fixes::advertise_multipart_http_push_uri,
    },
    Rule {
        resource_types: &["SoftwareInventory"],
        enabled: BmcQuirks::fw_inventory_wrong_release_date,
        fix: fixes::remove_wrong_release_date,
    },
    Rule {
        resource_types: &["Chassis"],
        enabled: BmcQuirks::bug_invalid_contained_by_fields,
        fix: fixes::remove_invalid_contained_by_fields,
    },
    Rule {
        resource_types: &["Chassis"],
        enabled: BmcQuirks::bug_annotated_chassis_certificates_link,
        fix: fixes::certificates_as_reference,
    },
    Rule {
        resource_types: &["Chassis"],
        enabled: BmcQuirks::bug_missing_chassis_type_field,
        fix: fixes::add_default_chassis_type,
    },
    Rule {
        resource_types: &["Chassis"],
        enabled: BmcQuirks::bug_missing_chassis_name_field,
        fix: fixes::add_default_chassis_name,
    },
    Rule {
        resource_types: &["Chassis"],
        enabled: BmcQuirks::bug_unadvertised_nvidia_chassis_reset,
        fix: fixes::advertise_bluefield_nvidia_chassis_reset,
    },
    Rule {
        resource_types: &["ComponentIntegrity"],
        enabled: BmcQuirks::bug_missing_component_integrity_target_uri_field,
        fix: fixes::add_default_component_integrity_target_uri,
    },
    Rule {
        resource_types: &["ComputerSystem"],
        enabled: BmcQuirks::computer_systems_wrong_last_reset_time,
        fix: fixes::remove_wrong_last_reset_time,
    },
    Rule {
        resource_types: &["ComputerSystem"],
        enabled: BmcQuirks::computer_systems_wrong_boot_progress_last_state_time,
        fix: fixes::remove_wrong_boot_progress_last_state_time,
    },
    Rule {
        resource_types: &["NetworkAdapter"],
        enabled: BmcQuirks::bug_empty_network_adapter_controllers,
        fix: fixes::normalize_empty_network_adapter_controllers,
    },
    Rule {
        resource_types: &["PCIeDevice"],
        enabled: BmcQuirks::bug_empty_pcie_interface,
        fix: fixes::remove_empty_pcie_interface,
    },
    Rule {
        resource_types: &["ComputerSystem"],
        enabled: BmcQuirks::vera_rubin_composite_boot_order_entries,
        fix: fixes::normalize_vera_rubin_composite_boot_order,
    },
    Rule {
        resource_types: &["Chassis"],
        enabled: BmcQuirks::bug_power_shelf_states,
        fix: fixes::normalize_power_shelf_states,
    },
    Rule {
        resource_types: &["Manager"],
        enabled: BmcQuirks::bug_power_shelf_states,
        fix: fixes::normalize_power_shelf_states,
    },
    Rule {
        resource_types: &["PowerSupply"],
        enabled: BmcQuirks::bug_power_shelf_states,
        fix: fixes::normalize_power_shelf_states,
    },
    Rule {
        resource_types: &["ManagerAccount"],
        enabled: BmcQuirks::bug_no_account_type_in_accounts,
        fix: fixes::append_default_account_type,
    },
    Rule {
        resource_types: &["ManagerAccount"],
        enabled: BmcQuirks::bug_password_expiration_without_seconds,
        fix: fixes::add_password_expiration_seconds,
    },
    // Keyed on the AccountService rather than on the collections it
    // inlines: a complete collection read on its own is left alone.
    Rule {
        resource_types: &["AccountService"],
        enabled: BmcQuirks::bug_incomplete_account_service_certificate_collection,
        fix: fixes::normalize_dpu_certificate_collection_stubs,
    },
    Rule {
        resource_types: &["Certificate"],
        enabled: BmcQuirks::certificate_type_wrong_pem_chain_case,
        fix: fixes::normalize_pem_chain_type,
    },
    // The Viking labels the certificate itself a `CertificateCollection`.
    Rule {
        resource_types: &["CertificateCollection"],
        enabled: BmcQuirks::certificate_type_wrong_pem_chain_case,
        fix: fixes::normalize_pem_chain_type,
    },
];

/// The rules a platform enables, one flag per rule in the table.
#[derive(Clone, Debug)]
pub struct Enabled(Arc<[bool]>);

impl Enabled {
    /// Whether no rule is enabled.
    pub fn is_empty(&self) -> bool {
        !self.0.contains(&true)
    }

    /// The enabled rules, in table order.
    fn rules(&self) -> impl Iterator<Item = &'static Rule> + '_ {
        RULES
            .iter()
            .zip(self.0.iter())
            .filter(|(_, enabled)| **enabled)
            .map(|(rule, _)| rule)
    }
}

// The platform's document repairs as one: the enabled rules for a
// document's type, in table order, at any depth.
impl Repair for Enabled {
    fn repair(&self, document: &mut Value) {
        if self.is_empty() {
            return;
        }
        walk(document, &|object| {
            TypeName::of(object).map_or_else(Vec::new, |type_name| {
                self.rules()
                    .filter(|rule| {
                        rule.resource_types
                            .iter()
                            .any(|name| type_name.is_named(name))
                    })
                    .map(|rule| -> Fix<'static> { &rule.fix })
                    .collect()
            })
        });
    }
}

/// The rules `quirks` enables. A platform that needs no document repair
/// has none.
pub fn enabled(quirks: &BmcQuirks) -> Enabled {
    Enabled(RULES.iter().map(|rule| (rule.enabled)(quirks)).collect())
}

/// A type as an `@odata.type` names it, version aside: in
/// `#Chassis.v1_22_0.Links`, the type `Links` of the schema `Chassis`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypeName<'a> {
    schema: &'a str,
    name: &'a str,
}

impl<'a> TypeName<'a> {
    /// The type `odata_type` names, with or without its `#` and version:
    /// `#Chassis.v1_22_0.Chassis` and `Chassis.Chassis` name one type.
    pub fn parse(odata_type: &'a str) -> Option<Self> {
        let qualified = odata_type.strip_prefix('#').unwrap_or(odata_type);
        let (schema, name) = qualified.rsplit_once('.')?;
        let schema = schema
            .rsplit_once('.')
            .filter(|(_, version)| is_version(version))
            .map_or(schema, |(schema, _)| schema);
        (!schema.is_empty() && !name.is_empty()).then_some(Self { schema, name })
    }

    /// The type an object's `@odata.type` names.
    pub fn of(object: &'a Map<String, Value>) -> Option<Self> {
        Self::parse(object.get("@odata.type")?.as_str()?)
    }

    /// Whether this is the type `named`: a schema and a type in it,
    /// `Chassis.Links`, or a resource type by its schema alone, `Chassis`
    /// for `Chassis.Chassis`.
    pub fn is_named(self, named: &str) -> bool {
        TypeName::parse(named).map_or_else(
            || self.schema == named && self.name == named,
            |named| named == self,
        )
    }
}

/// Whether a segment of an `@odata.type` is a version, such as `v1_22_0`.
fn is_version(segment: &str) -> bool {
    segment
        .strip_prefix('v')
        .is_some_and(|number| number.starts_with(|c: char| c.is_ascii_digit()))
}

/// A rewrite of one document.
pub type Fix<'f> = &'f (dyn Fn(Value) -> Value + Send + Sync);

/// Applies to every object in `value` the fixes `pick` chooses for it, the
/// object before its children, so a member a device expanded inline is
/// repaired at any depth. An object nothing is chosen for is left where it
/// is, untouched.
pub fn walk<'f>(value: &mut Value, pick: &impl Fn(&Map<String, Value>) -> Vec<Fix<'f>>) {
    match value {
        Value::Object(object) => {
            // Chosen while the object is borrowed; an empty list does not
            // allocate, so an object nothing applies to costs no allocation.
            let fixes = pick(object);
            if !fixes.is_empty() {
                let taken = mem::take(value);
                *value = fixes.into_iter().fold(taken, |value, fix| fix(value));
            }
            if let Value::Object(members) = value {
                for child in members.values_mut() {
                    walk(child, pick);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                walk(item, pick);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::RootEvidence;

    fn enabled_for(root: &Value) -> Enabled {
        enabled(&BmcQuirks::classify(&RootEvidence::from_root(root)))
    }

    fn repaired(enabled: &Enabled, mut value: Value) -> Value {
        enabled.repair(&mut value);
        value
    }

    #[test]
    fn a_type_is_its_schema_and_name_in_any_version() {
        let named = |odata_type: &str, named: &str| {
            TypeName::parse(odata_type).is_some_and(|type_name| type_name.is_named(named))
        };
        let inventory = "#SoftwareInventory.v1_4_0.SoftwareInventory";
        assert!(named(inventory, "SoftwareInventory"));
        assert!(named(inventory, "SoftwareInventory.SoftwareInventory"));
        assert!(named(
            inventory,
            "#SoftwareInventory.v1_0_0.SoftwareInventory"
        ));
        assert!(named(
            "#SoftwareInventoryCollection.SoftwareInventoryCollection",
            "SoftwareInventoryCollection"
        ));
        assert!(named("Chassis.v1_2_0.Chassis", "Chassis"));
        assert!(named("#Chassis.v1_22_0.Links", "Chassis.Links"));
        assert!(named(
            "#NvidiaChassis.v1_4_0.NvidiaCBCChassis",
            "NvidiaChassis.NvidiaCBCChassis"
        ));

        // Another type of the schema is not its resource type.
        assert!(!named("#Chassis.v1_22_0.Links", "Chassis"));
        assert!(!named("#Chassis.v1_22_0.Chassis", "Chassis.Links"));
        assert!(!named("#ChassisCollection.ChassisCollection", "Chassis"));

        assert!(TypeName::parse("#").is_none());
        assert!(TypeName::parse("#Chassis").is_none());
    }

    #[test]
    fn a_platform_without_document_repairs_enables_none() {
        assert!(enabled_for(&json!({ "Vendor": "Contoso" })).is_empty());
        assert!(enabled_for(&json!({ "Vendor": "Supermicro" })).is_empty());
        assert!(!enabled_for(&json!({ "Vendor": "Dell" })).is_empty());
    }

    #[test]
    fn bluefield_null_members_are_normalized_only_in_listed_collections() {
        let document = json!({
            "@odata.type": "#Chassis.v1_22_0.Chassis",
            "Members": null,
            "Processors": {
                "@odata.type": "#ProcessorCollection.ProcessorCollection",
                "Members": null,
                "Members@odata.count": 0,
            },
            "Storage": {
                "@odata.type": "#StorageCollection.StorageCollection",
                "Members": null,
            },
            "BootOptions": {
                "@odata.type": "#BootOptionCollection.BootOptionCollection",
                "Members": [{ "@odata.id": "/redfish/v1/Systems/Bluefield/BootOptions/Boot0001" }],
            },
            "Oem": { "Members": null },
        });
        let bluefield = enabled_for(&json!({ "Vendor": "Nvidia", "Product": "BlueField-3 DPU" }));
        let mut expected = document.clone();
        expected["Storage"]["Members"] = json!([]);
        assert_eq!(repaired(&bluefield, document.clone()), expected);

        let hpe = enabled_for(&json!({ "Vendor": "HPE" }));
        assert_eq!(repaired(&hpe, document.clone()), document);
    }

    #[test]
    fn a_power_shelfs_standby_and_sleep_states_read_as_named_states() {
        for root in [
            json!({ "Vendor": "LITE-ON Technology" }),
            json!({ "RedfishVersion": "1.9.0" }),
        ] {
            let shelf = enabled_for(&root);
            for odata_type in [
                "#Chassis.v1_23_0.Chassis",
                "#Manager.v1_19_0.Manager",
                "#PowerSupply.v1_5_0.PowerSupply",
            ] {
                let standby = json!({
                    "@odata.type": odata_type,
                    "Status": { "State": "Standby", "Health": "OK" },
                });
                assert_eq!(
                    repaired(&shelf, standby.clone())["Status"],
                    json!({ "State": "StandbySpare", "Health": "OK" }),
                    "{root} {odata_type}"
                );

                let sleep = json!({
                    "@odata.type": odata_type,
                    "Status": { "State": "Sleep", "Health": "OK" },
                });
                assert_eq!(
                    repaired(&shelf, sleep.clone())["Status"],
                    json!({ "State": "StandbyOffline", "Health": "OK" }),
                    "{root} {odata_type}"
                );

                let enabled = json!({
                    "@odata.type": odata_type,
                    "Status": { "State": "Enabled" },
                });
                assert_eq!(repaired(&shelf, enabled.clone()), enabled);

                let hpe = enabled_for(&json!({ "Vendor": "HPE" }));
                assert_eq!(repaired(&hpe, standby.clone()), standby);
                assert_eq!(repaired(&hpe, sleep.clone()), sleep);
            }
        }
    }

    #[test]
    fn a_repair_reaches_a_member_expanded_inline() {
        let collection = json!({
            "@odata.id": "/redfish/v1/UpdateService/FirmwareInventory",
            "@odata.type": "#SoftwareInventoryCollection.SoftwareInventoryCollection",
            "Members": [{
                "@odata.id": "/redfish/v1/UpdateService/FirmwareInventory/BMC",
                "@odata.type": "#SoftwareInventory.v1_4_0.SoftwareInventory",
                "Id": "BMC",
                "ReleaseDate": "00:00:00Z",
            }],
        });

        let dell = enabled_for(&json!({ "Vendor": "Dell" }));
        let mended = repaired(&dell, collection.clone());
        assert!(mended["Members"][0].get("ReleaseDate").is_none());
        assert_eq!(mended["Members"][0]["Id"], "BMC");

        // Another platform's documents are left exactly as they came.
        let hpe = enabled_for(&json!({ "Vendor": "HPE" }));
        assert_eq!(repaired(&hpe, collection.clone()), collection);
    }

    #[test]
    fn the_repairs_for_one_type_apply_in_table_order() {
        let viking = enabled_for(&json!({ "Vendor": "AMI", "RedfishVersion": "1.11.0" }));
        let chassis = json!({ "@odata.type": "#Chassis.v1_2_0.Chassis", "Id": "1U" });

        let patched = repaired(&viking, chassis.clone());
        assert_eq!(patched["ChassisType"], "Other");
        assert_eq!(patched["Name"], "Unnamed chassis");

        let hpe = enabled_for(&json!({ "Vendor": "HPE" }));
        assert_eq!(repaired(&hpe, chassis.clone()), chassis);
    }

    #[test]
    fn a_rule_does_not_reach_another_type_of_its_schema() {
        let viking = enabled_for(&json!({ "Vendor": "AMI", "RedfishVersion": "1.11.0" }));
        let links = json!({ "@odata.type": "#Chassis.v1_2_0.Links", "Contains": [] });
        let chassis = json!({
            "@odata.type": "#Chassis.v1_2_0.Chassis",
            "Id": "1U",
            "Links": links,
        });

        let patched = repaired(&viking, chassis);
        assert_eq!(patched["ChassisType"], "Other");
        assert_eq!(patched["Links"], links);
    }

    #[test]
    fn an_empty_network_adapter_controllers_object_reads_as_an_empty_list() {
        let dell = enabled_for(&json!({ "Vendor": "Dell" }));
        let empty = json!({
            "@odata.type": "#NetworkAdapter.v1_11_0.NetworkAdapter",
            "Id": "NIC.Slot.36",
            "Controllers": {},
        });
        assert_eq!(repaired(&dell, empty.clone())["Controllers"], json!([]));

        let listed = json!({
            "@odata.type": "#NetworkAdapter.v1_11_0.NetworkAdapter",
            "Id": "NIC.Embedded.1",
            "Controllers": [{
                "ControllerCapabilities": { "NetworkPortCount": 1 },
            }],
        });
        assert_eq!(repaired(&dell, listed.clone()), listed);

        // An object that is not empty is a different fault and stays.
        let reference = json!({
            "@odata.type": "#NetworkAdapter.v1_11_0.NetworkAdapter",
            "Id": "NIC.Slot.1",
            "Controllers": {
                "@odata.id": "/redfish/v1/Chassis/1/NetworkAdapters/NIC.Slot.1",
            },
        });
        assert_eq!(repaired(&dell, reference.clone()), reference);

        let hpe = enabled_for(&json!({ "Vendor": "HPE" }));
        assert_eq!(repaired(&hpe, empty.clone()), empty);
    }

    #[test]
    fn an_empty_pcie_interface_string_is_removed() {
        let xcc = enabled_for(&json!({ "Vendor": "Lenovo" }));
        let vroc = json!({
            "@odata.type": "#PCIeDevice.v1_19_0.PCIeDevice",
            "Id": "ob0_0x140005",
            "Model": "Intel VROC 9.1",
            "PCIeInterface": "",
        });
        let mended = repaired(&xcc, vroc.clone());
        assert!(mended.get("PCIeInterface").is_none());
        assert_eq!(mended["Model"], "Intel VROC 9.1");

        let nic = json!({
            "@odata.type": "#PCIeDevice.v1_19_0.PCIeDevice",
            "Id": "slot_1",
            "PCIeInterface": { "PCIeType": "Gen5", "LanesInUse": 16 },
        });
        assert_eq!(repaired(&xcc, nic.clone()), nic);

        let lenovo_ami = enabled_for(&json!({ "Vendor": "Lenovo", "Oem": { "Ami": {} } }));
        assert_eq!(repaired(&lenovo_ami, vroc.clone()), vroc);
        let hpe = enabled_for(&json!({ "Vendor": "HPE" }));
        assert_eq!(repaired(&hpe, vroc.clone()), vroc);
    }

    #[test]
    fn a_missing_component_integrity_target_uri_reads_as_empty() {
        let ingrasys = enabled_for(&json!({ "Vendor": "Ingrasys" }));
        let bluefield = json!({
            "@odata.id": "/redfish/v1/ComponentIntegrity/BlueField_0",
            "@odata.type": "#ComponentIntegrity.v1_0_0.ComponentIntegrity",
            "Id": "BlueField_0",
        });
        assert_eq!(
            repaired(&ingrasys, bluefield.clone())["TargetComponentURI"],
            ""
        );

        // An expanded collection carries the member inline.
        let collection = json!({
            "@odata.id": "/redfish/v1/ComponentIntegrity",
            "@odata.type": "#ComponentIntegrityCollection.ComponentIntegrityCollection",
            "Members": [bluefield],
        });
        assert_eq!(
            repaired(&ingrasys, collection)["Members"][0]["TargetComponentURI"],
            ""
        );

        let reported = json!({
            "@odata.type": "#ComponentIntegrity.v1_0_0.ComponentIntegrity",
            "Id": "IRoT_CX_0",
            "TargetComponentURI": "/redfish/v1/Chassis/IRoT_CX_0",
        });
        assert_eq!(repaired(&ingrasys, reported.clone()), reported);

        let nvidia = enabled_for(&json!({ "Vendor": "NVIDIA", "Product": "VR NVL72" }));
        assert_eq!(repaired(&nvidia, bluefield.clone()), bluefield);
    }

    #[test]
    fn the_viking_certificate_is_repaired_under_either_label() {
        let viking = enabled_for(&json!({ "Vendor": "AMI", "RedfishVersion": "1.11.0" }));
        for odata_type in [
            "#Certificate.v1_8_0.Certificate",
            "#CertificateCollection.CertificateCollection",
        ] {
            let certificate = json!({ "@odata.type": odata_type, "CertificateType": "PEMChain" });
            assert_eq!(
                repaired(&viking, certificate)["CertificateType"],
                "PEMchain"
            );
        }
    }
}
