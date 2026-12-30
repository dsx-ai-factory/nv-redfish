// SPDX-FileCopyrightText: Copyright (c) 2025-2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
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

//! The quirks an endpoint has, decided from what its service root says:
//! every rule the root matches adds its quirks.

use serde_json::Value;

use crate::fixes;

/// What a service root says about the device: the evidence the quirk
/// rules match, borrowed from the raw root with
/// [`RootEvidence::from_root`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RootEvidence<'a> {
    /// The root's `Vendor`.
    pub vendor: Option<&'a str>,
    /// The root's `Product`.
    pub product: Option<&'a str>,
    /// The root's `RedfishVersion`.
    pub redfish_version: Option<&'a str>,
    /// The root's `Oem.Ami.RtpVersion`, the version of AMI's Redfish
    /// Technology Pack: 13.09.1 on the GB300 host BMC, 13.06 on a Gigabyte
    /// HGX B300 host BMC.
    pub ami_rtp_version: Option<&'a str>,
    /// Whether the root carries an `Oem.Ami` object, as Lenovo trays
    /// running AMI firmware do under their own vendor.
    pub ami_oem: bool,
}

impl<'a> RootEvidence<'a> {
    /// The evidence a raw service root document carries.
    #[must_use]
    pub fn from_root(root: &'a Value) -> Self {
        let text = |pointer: &str| root.pointer(pointer).and_then(Value::as_str);
        Self {
            vendor: text("/Vendor"),
            product: text("/Product"),
            redfish_version: text("/RedfishVersion"),
            ami_rtp_version: text("/Oem/Ami/RtpVersion"),
            ami_oem: root.pointer("/Oem/Ami").is_some(),
        }
    }

    /// Whether the root's `Vendor` is exactly `vendor`.
    #[must_use]
    pub fn vendor_is(&self, vendor: &str) -> bool {
        self.vendor == Some(vendor)
    }

    fn product_is(&self, product: &str) -> bool {
        self.product == Some(product)
    }

    fn redfish_version_is(&self, version: &str) -> bool {
        self.redfish_version == Some(version)
    }

    fn ami_rtp_version_is(&self, version: &str) -> bool {
        self.ami_rtp_version == Some(version)
    }
}

// One quirk a device can have; each is read by one `BmcQuirks` predicate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quirk {
    FilteredLogEntriesCount,
    IncompleteLogEntryRead,
    NoAccountTypeInAccounts,
    IncompleteAccountServiceCertificateCollection,
    FwInventoryWrongReleaseDate,
    JobLocationInCreateResponse,
    InvalidContainedByFields,
    AnnotatedChassisCertificatesLink,
    MissingRootNavProperties,
    MissingChassisTypeField,
    MissingChassisNameField,
    DpuOemComputerSystem,
    MissingUpdateServiceNameField,
    MissingComponentIntegrityTargetUriField,
    CertificateTypeWrongPemChainCase,
    ComputerSystemsWrongLastResetTime,
    ComputerSystemsWrongBootProgressLastStateTime,
    EmptyNetworkAdapterControllers,
    EmptyPcieInterface,
    SseNoMemberId,
    SseEmptyLogEntry,
    SseWrongTimestampOffset,
    SseTimestampWithoutOffset,
    SseMissingEventType,
    SseMissingEnvelopeIds,
    CompositeBootOrderEntries,
    WrongComputerSystemMembers,
    WrongManagerMembers,
    ResetToDefaultsTypeParameter,
    PowerSupplyLocationIndicatorObject,
    PowerShelfStates,
    ExpandIsNotWorkingProperly,
    NullableMembers,
    RejectsOwnEtag,
    RejectsWildcardEtag,
    SuccessAsExtendedInfoError,
    PasswordExpirationWithoutSeconds,
    AcceptedUpdateWithoutTask,
    AcceptedActionWithoutTask,
    AnnotationOnlyUpdateReply,
    UnadvertisedNvidiaChassisReset,
    UnadvertisedMultipartHttpPushUri,
}

// Devices whose service root `covers` matches have `quirks`.
struct Rule {
    covers: fn(&RootEvidence<'_>) -> bool,
    quirks: &'static [Quirk],
}

// A device has the quirks of every rule its service root matches. A rule
// only ever adds quirks, so a rule for one product cannot take away the
// quirks the rules for its vendor give it. A product without one of its
// vendor's quirks is excluded by name in that quirk's rule.
const RULES: &[Rule] = &[
    Rule {
        covers: |root| root.vendor_is("HPE"),
        quirks: &[
            Quirk::NoAccountTypeInAccounts,
            Quirk::RejectsWildcardEtag,
            Quirk::SuccessAsExtendedInfoError,
        ],
    },
    Rule {
        covers: |root| root.vendor_is("Dell"),
        quirks: &[
            Quirk::FwInventoryWrongReleaseDate,
            Quirk::JobLocationInCreateResponse,
            Quirk::ComputerSystemsWrongLastResetTime,
            Quirk::ComputerSystemsWrongBootProgressLastStateTime,
            Quirk::EmptyNetworkAdapterControllers,
            Quirk::SseWrongTimestampOffset,
            Quirk::ExpandIsNotWorkingProperly,
        ],
    },
    // AMI MegaRAC firmware, including Lenovo trays (HS350x class) that keep
    // the Lenovo vendor but expose an AMI OEM object in the service root.
    Rule {
        covers: |root| root.vendor_is("AMI") || (root.vendor_is("Lenovo") && root.ami_oem),
        quirks: &[Quirk::RejectsOwnEtag],
    },
    // Lenovo trays (HS350x class) on AMI MegaRAC firmware.
    Rule {
        covers: |root| root.vendor_is("Lenovo") && root.ami_oem,
        quirks: &[Quirk::UnadvertisedMultipartHttpPushUri],
    },
    // Lenovo XClarity Controller firmware: Lenovo, without AMI's OEM object.
    Rule {
        covers: |root| root.vendor_is("Lenovo") && !root.ami_oem,
        quirks: &[
            Quirk::PasswordExpirationWithoutSeconds,
            Quirk::AnnotationOnlyUpdateReply,
            Quirk::EmptyPcieInterface,
        ],
    },
    // The H100 Viking.
    Rule {
        covers: |root| root.vendor_is("AMI") && root.redfish_version_is("1.11.0"),
        quirks: &[
            Quirk::InvalidContainedByFields,
            Quirk::AnnotatedChassisCertificatesLink,
            Quirk::MissingRootNavProperties,
            Quirk::MissingChassisTypeField,
            Quirk::MissingChassisNameField,
            Quirk::MissingUpdateServiceNameField,
            Quirk::CertificateTypeWrongPemChainCase,
            Quirk::WrongComputerSystemMembers,
            Quirk::WrongManagerMembers,
            Quirk::ExpandIsNotWorkingProperly,
            Quirk::UnadvertisedMultipartHttpPushUri,
        ],
    },
    // The GB300 host BMC on AMI firmware, told apart from other AMI BMCs by
    // the OEM `RtpVersion` its service root exposes.
    Rule {
        covers: |root| root.vendor_is("AMI") && root.ami_rtp_version_is("13.09.1"),
        quirks: &[Quirk::ExpandIsNotWorkingProperly],
    },
    // A Gigabyte HGX B300 host BMC on AMI firmware (Redfish 1.15.1), told
    // apart from other AMI BMCs by the OEM `RtpVersion` its service root
    // exposes.
    Rule {
        covers: |root| root.vendor_is("AMI") && root.ami_rtp_version_is("13.06"),
        quirks: &[Quirk::ExpandIsNotWorkingProperly],
    },
    // A Compal HGX B300 host BMC on AMI firmware (RtpVersion 13.03).
    Rule {
        covers: |root| root.vendor_is("AMI") && root.ami_rtp_version_is("13.03"),
        quirks: &[Quirk::ExpandIsNotWorkingProperly],
    },
    // NVIDIA's BMC firmware.
    Rule {
        covers: |root| root.vendor_is("NVIDIA"),
        quirks: &[Quirk::SseNoMemberId, Quirk::SseMissingEventType],
    },
    // NVIDIA's BMC firmware, except on the NVLink switch tray.
    Rule {
        covers: |root| root.vendor_is("NVIDIA") && !root.product_is("P3809"),
        quirks: &[Quirk::FilteredLogEntriesCount],
    },
    // The Vera Rubin host BMC.
    Rule {
        covers: |root| root.vendor_is("NVIDIA") && root.product_is("VR NVL72"),
        quirks: &[
            Quirk::SseEmptyLogEntry,
            Quirk::SseMissingEnvelopeIds,
            Quirk::CompositeBootOrderEntries,
        ],
    },
    // The GB200 and GB300 host BMCs on NVIDIA's firmware.
    Rule {
        covers: |root| root.vendor_is("NVIDIA") && root.product_is("GB BMC"),
        quirks: &[
            Quirk::ExpandIsNotWorkingProperly,
            Quirk::IncompleteAccountServiceCertificateCollection,
        ],
    },
    // BlueField DPUs: their service roots use an `Nvidia` vendor with these
    // product names; BlueField-4 reports `BlueField-4`.
    Rule {
        covers: |root| {
            root.vendor_is("Nvidia")
                && (root.product_is("Nvidia-BMCMezz")
                    || root.product_is("BlueField-3 DPU")
                    || root.product_is("BlueField-3 SuperNIC")
                    || root.product_is("BlueField-4"))
        },
        quirks: &[
            Quirk::IncompleteAccountServiceCertificateCollection,
            Quirk::DpuOemComputerSystem,
            Quirk::NullableMembers,
        ],
    },
    // Ingrasys ODM Vera Rubin NVL trays, on AMI's OpenBMC firmware under
    // their own vendor.
    Rule {
        covers: |root| root.vendor_is("Ingrasys"),
        quirks: &[Quirk::MissingComponentIntegrityTargetUriField],
    },
    // Wiwynn ODM GB200 NVL trays, which report their own vendor rather
    // than `NVIDIA`.
    Rule {
        covers: |root| root.vendor_is("WIWYNN"),
        quirks: &[Quirk::SseNoMemberId, Quirk::SseMissingEventType],
    },
    Rule {
        covers: |root| root.vendor_is("Supermicro"),
        quirks: &[
            Quirk::AcceptedUpdateWithoutTask,
            Quirk::AcceptedActionWithoutTask,
        ],
    },
    // Supermicro's own BMC firmware. Its GB NVL trays run OpenBMC under the
    // same vendor and are excluded by product.
    Rule {
        covers: |root| {
            root.vendor_is("Supermicro")
                && !["GB BMC", "GB200 NVL", "GB NVL"]
                    .iter()
                    .any(|product| root.product_is(product))
        },
        quirks: &[Quirk::RejectsWildcardEtag, Quirk::SseTimestampWithoutOffset],
    },
    // BlueField-4 DPUs, which some firmware names by board, `B4240V`.
    Rule {
        covers: |root| {
            root.vendor_is("Nvidia")
                && (root.product_is("BlueField-4") || root.product_is("B4240V"))
        },
        quirks: &[Quirk::UnadvertisedNvidiaChassisReset],
    },
    // Lite-On power shelves that name their vendor.
    Rule {
        covers: |root| {
            root.vendor
                .is_some_and(|vendor| vendor.starts_with("LITE-ON"))
        },
        quirks: &[
            Quirk::ResetToDefaultsTypeParameter,
            Quirk::PowerSupplyLocationIndicatorObject,
            Quirk::PowerShelfStates,
            Quirk::IncompleteLogEntryRead,
        ],
    },
    // A service root that names no vendor and reports Redfish 1.9.0, as
    // Lite-On power shelves often do; Delta shelves do too.
    Rule {
        covers: |root| root.vendor.is_none() && root.redfish_version_is("1.9.0"),
        quirks: &[Quirk::PowerShelfStates],
    },
];

/// The quirks of one endpoint. Decided once, from its service root, and
/// consulted for every workaround afterwards.
#[derive(Debug)]
pub struct BmcQuirks {
    quirks: Vec<Quirk>,
}

impl BmcQuirks {
    /// The quirks of the endpoint whose service root carries `evidence`:
    /// those of every rule it matches. An endpoint no rule matches has no
    /// quirks.
    #[must_use]
    pub fn classify(evidence: &RootEvidence<'_>) -> Self {
        let mut quirks = Vec::new();
        for rule in RULES.iter().filter(|rule| (rule.covers)(evidence)) {
            for quirk in rule.quirks {
                if !quirks.contains(quirk) {
                    quirks.push(*quirk);
                }
            }
        }
        Self { quirks }
    }

    fn has(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }

    /// A filtered log entry collection can report the unfiltered count in
    /// `Members@odata.count`.
    #[must_use]
    pub fn bug_filtered_log_entries_count(&self) -> bool {
        self.has(Quirk::FilteredLogEntriesCount)
    }

    /// Lite-On shelves drop `Message` details and `AdditionalData` from a
    /// log entry read on its own; the entries collection keeps them.
    #[must_use]
    pub fn bug_incomplete_log_entry_read(&self, owner_manufacturer: Option<&str>) -> bool {
        self.has(Quirk::IncompleteLogEntryRead) || is_liteon(owner_manufacturer)
    }

    /// `AccountTypes` is required by the schema, but some vendors omit it,
    /// on account reads and on the account a create or update answers
    /// with.
    #[must_use]
    pub fn bug_no_account_type_in_accounts(&self) -> bool {
        self.has(Quirk::NoAccountTypeInAccounts)
    }

    /// A DPU or GB host BMC inlines the AccountService's certificate
    /// collections as stubs that lack the `Name` every resource requires.
    pub(crate) fn bug_incomplete_account_service_certificate_collection(&self) -> bool {
        self.has(Quirk::IncompleteAccountServiceCertificateCollection)
    }

    /// `ReleaseDate` in the firmware inventory is `00:00:00Z`, which is not
    /// a `DateTimeOffset`.
    pub(crate) fn fw_inventory_wrong_release_date(&self) -> bool {
        self.has(Quirk::FwInventoryWrongReleaseDate)
    }

    /// iDRAC answers a Volume create with 200 or 201 and the URI of the
    /// Dell job that will build the volume (in `Location` or as the body's
    /// `@odata.id`) instead of 202 Accepted.
    #[must_use]
    pub fn bug_job_location_in_create_response(&self) -> bool {
        self.has(Quirk::JobLocationInCreateResponse)
    }

    /// `Links.ContainedBy` on a chassis carries fields beyond `@odata.id`.
    pub(crate) fn bug_invalid_contained_by_fields(&self) -> bool {
        self.has(Quirk::InvalidContainedByFields)
    }

    /// The `Certificates` link on a chassis carries `Members@odata.count`, so
    /// it reads as an expanded collection that lacks the required
    /// `@odata.type`.
    pub(crate) fn bug_annotated_chassis_certificates_link(&self) -> bool {
        self.has(Quirk::AnnotatedChassisCertificatesLink)
    }

    /// The service root omits navigation properties that a direct GET
    /// still serves: Vikings before a BMC reset.
    #[must_use]
    pub fn bug_missing_root_nav_properties(&self) -> bool {
        self.has(Quirk::MissingRootNavProperties)
    }

    /// A chassis omits `ChassisType`, which the schema requires.
    pub(crate) fn bug_missing_chassis_type_field(&self) -> bool {
        self.has(Quirk::MissingChassisTypeField)
    }

    /// A chassis omits `Name`, which every resource requires.
    pub(crate) fn bug_missing_chassis_name_field(&self) -> bool {
        self.has(Quirk::MissingChassisNameField)
    }

    /// Lite-On power shelves report `Status.State` `Standby`, and `Sleep`
    /// once forced off, which are not `Resource.State`s, on their power
    /// supplies, manager and chassis. A vendor-less Redfish 1.9.0 root, a
    /// Lite-On or a Delta shelf, gets the repair too: it rewrites only those
    /// two values, which no schema allows.
    pub(crate) fn bug_power_shelf_states(&self) -> bool {
        self.has(Quirk::PowerShelfStates)
    }

    /// A DPU serves the computer system's `Oem.Nvidia` object as a separate
    /// resource, inlining only a partially expanded stub. The extra fetch
    /// is restricted to this platform.
    #[must_use]
    pub fn bug_dpu_oem_computer_system(&self) -> bool {
        self.has(Quirk::DpuOemComputerSystem)
    }

    /// The update service omits `Name`, which every resource requires.
    pub(crate) fn bug_missing_update_service_name_field(&self) -> bool {
        self.has(Quirk::MissingUpdateServiceNameField)
    }

    /// Ingrasys trays list a `ComponentIntegrity` member, `BlueField_0`,
    /// without the `TargetComponentURI` the schema requires, which fails
    /// every read of it, the collection's members included.
    pub(crate) fn bug_missing_component_integrity_target_uri_field(&self) -> bool {
        self.has(Quirk::MissingComponentIntegrityTargetUriField)
    }

    /// The H100 Viking reports the standard `PEMchain` certificate type as
    /// `PEMChain`.
    pub(crate) fn certificate_type_wrong_pem_chain_case(&self) -> bool {
        self.has(Quirk::CertificateTypeWrongPemChainCase)
    }

    /// `LastResetTime` on a computer system is `0000-00-00T00:00:00+00:00`,
    /// which is not a `DateTimeOffset`.
    pub(crate) fn computer_systems_wrong_last_reset_time(&self) -> bool {
        self.has(Quirk::ComputerSystemsWrongLastResetTime)
    }

    /// iDRAC sends `BootProgress.LastStateTime` as `00:00:00Z` while the
    /// host is off. That is not a `DateTimeOffset`.
    pub(crate) fn computer_systems_wrong_boot_progress_last_state_time(&self) -> bool {
        self.has(Quirk::ComputerSystemsWrongBootProgressLastStateTime)
    }

    /// iDRAC reports `Controllers` on an empty network adapter slot as
    /// `{}`. The schema types it as a collection, so the empty value is
    /// `[]`.
    pub(crate) fn bug_empty_network_adapter_controllers(&self) -> bool {
        self.has(Quirk::EmptyNetworkAdapterControllers)
    }

    /// Lenovo XCC 3 reports `PCIeInterface` as `""` on a PCIe device without
    /// one, such as the Intel VROC RAID controller. The schema types it as
    /// an object, so one such device fails the whole PCIe device collection.
    pub(crate) fn bug_empty_pcie_interface(&self) -> bool {
        self.has(Quirk::EmptyPcieInterface)
    }

    /// Event records in the SSE payload omit `MemberId`.
    pub(crate) fn event_service_sse_no_member_id(&self) -> bool {
        self.has(Quirk::SseNoMemberId)
    }

    /// Event records in the SSE payload carry an empty object instead of a
    /// `LogEntry` reference.
    pub(crate) fn event_service_sse_empty_log_entry(&self) -> bool {
        self.has(Quirk::SseEmptyLogEntry)
    }

    /// Event records in the SSE payload stamp `EventTimestamp` with a
    /// compact timezone offset such as `-0600`.
    pub(crate) fn event_service_sse_wrong_timestamp_offset(&self) -> bool {
        self.has(Quirk::SseWrongTimestampOffset)
    }

    /// Event records in the SSE payload stamp `EventTimestamp` in UTC
    /// without any offset, such as `2026-12-14T07:01:24`.
    pub(crate) fn event_service_sse_timestamp_without_offset(&self) -> bool {
        self.has(Quirk::SseTimestampWithoutOffset)
    }

    /// Event records in the SSE payload omit `EventType`.
    pub(crate) fn event_service_sse_missing_event_type(&self) -> bool {
        self.has(Quirk::SseMissingEventType)
    }

    /// Event envelopes omit both `Id` and `@odata.id` while the stream
    /// carries an SSE id.
    pub(crate) fn event_service_sse_missing_envelope_ids(&self) -> bool {
        self.has(Quirk::SseMissingEnvelopeIds)
    }

    /// Vera Rubin host BMCs report composite `BootOrder` entries such as
    /// `"Boot0019: Ubuntu"` while boot option resources use the bare
    /// reference.
    pub(crate) fn vera_rubin_composite_boot_order_entries(&self) -> bool {
        self.has(Quirk::CompositeBootOrderEntries)
    }

    /// Vikings list wrong members in the computer system collection; the
    /// filter keeps the ones that are systems.
    #[must_use]
    pub fn filter_computer_system_odata_ids(&self) -> Option<fn(&str) -> bool> {
        self.has(Quirk::WrongComputerSystemMembers)
            .then_some(|odata_id| {
                odata_id.ends_with("/DGX") || odata_id.ends_with("/HGX_Baseboard_0")
            })
    }

    /// Vikings list wrong members in the manager collection; the filter
    /// keeps the ones that are managers.
    #[must_use]
    pub fn filter_manager_odata_ids(&self) -> Option<fn(&str) -> bool> {
        self.has(Quirk::WrongManagerMembers).then_some(|odata_id| {
            odata_id.ends_with("/BMC")
                || odata_id.ends_with("/HGX_BMC_0")
                || odata_id.ends_with("/HGX_FabricManager_0")
        })
    }

    /// Lite-On power shelves advertise `ResetType` for
    /// `Manager.ResetToDefaults` but reject it, requiring the parameter to
    /// be named `ResetToDefaultsType`.
    ///
    /// Their service root often omits `Vendor` and is then
    /// indistinguishable from a Delta shelf, so the manager's own
    /// `Manufacturer` is checked too.
    #[must_use]
    pub fn bug_reset_to_defaults_type_parameter(&self, manager_manufacturer: Option<&str>) -> bool {
        self.has(Quirk::ResetToDefaultsTypeParameter) || is_liteon(manager_manufacturer)
    }

    /// Lite-On PMC 2.3.3+ reports `PowerSupply.LocationIndicatorActive` as
    /// an LED-state object instead of a boolean. Returns the repair when the
    /// service root, or the manufacturer of the chassis holding the
    /// supplies, says Lite-On.
    ///
    /// This is the one document repair decided per resource rather than
    /// from the service root: a shelf's root often omits `Vendor`, and is
    /// then told apart from a Delta shelf only by its chassis. The chassis
    /// wrapper applies it to the supplies it reads.
    #[must_use]
    pub fn power_supply_location_indicator_repair(
        &self,
        chassis_manufacturer: Option<&str>,
    ) -> Option<fn(Value) -> Value> {
        (self.has(Quirk::PowerSupplyLocationIndicatorObject) || is_liteon(chassis_manufacturer))
            .then_some(
                fixes::remove_invalid_power_supply_location_indicator_active as fn(Value) -> Value,
            )
    }

    /// `$expand` responses drop required fields (`Id`, `Name`,
    /// `ChassisType`) from embedded members while the standalone GETs are
    /// complete, so expansion is not used and each member is fetched on its
    /// own. Seen on the Viking, and on GB300 host BMCs with AMI or NVIDIA
    /// firmware. A Gigabyte HGX B300 host BMC on AMI firmware also inlines
    /// chassis members without `Name`, `Model` and `SerialNumber`.
    #[must_use]
    pub fn expand_is_not_working_properly(&self) -> bool {
        self.has(Quirk::ExpandIsNotWorkingProperly)
    }

    /// A collection's `Members` is `null` rather than `[]`.
    #[must_use]
    pub fn bug_nullable_members(&self) -> bool {
        self.has(Quirk::NullableMembers)
    }

    /// AMI MegaRAC firmware requires `If-Match` on PATCH but rejects the
    /// ETag it served, accepting only `*`.
    pub(crate) fn bug_rejects_own_etag(&self) -> bool {
        self.has(Quirk::RejectsOwnEtag)
    }

    /// HPE iLO and Supermicro answer `If-Match: *` with `412` and leave
    /// `@odata.etag` out of members they expand inline, so a write without
    /// an ETag reads the resource on its own for one first. Seen on iLO 5,
    /// iLO 6, and a Supermicro X14 BMC (firmware 01.06.01.00) for
    /// `HostInterfaces/1`.
    pub(crate) fn bug_rejects_wildcard_etag(&self) -> bool {
        self.has(Quirk::RejectsWildcardEtag)
    }

    /// HPE iLO answers a property change it accepted but has not yet put in
    /// effect, or one that changed nothing, with a `200` whose body is an
    /// `error` coded `iLO.0.10.ExtendedInfo`, so the transport reports it as
    /// failed. A write is that reply as a message instead.
    pub(crate) fn bug_success_as_extended_info_error(&self) -> bool {
        self.has(Quirk::SuccessAsExtendedInfoError)
    }

    /// Lenovo XCC 3 writes an account's `PasswordExpiration` without
    /// seconds, which an `Edm.DateTimeOffset` requires.
    pub(crate) fn bug_password_expiration_without_seconds(&self) -> bool {
        self.has(Quirk::PasswordExpirationWithoutSeconds)
    }

    /// Supermicro answers a staged settings change with `202 Accepted` and
    /// nothing to poll: no `Location` and no Task.
    pub(crate) fn bug_accepted_update_without_task(&self) -> bool {
        self.has(Quirk::AcceptedUpdateWithoutTask)
    }

    /// Supermicro answers an action that stages a change, such as a BIOS
    /// password change, with `202 Accepted` and nothing to poll: no
    /// `Location` and no Task.
    pub(crate) fn bug_accepted_action_without_task(&self) -> bool {
        self.has(Quirk::AcceptedActionWithoutTask)
    }

    /// Lenovo XCC 3 answers a BIOS update it applied with `200` and a body
    /// naming only `@odata.context` and `@odata.type`: neither the resource
    /// nor a message.
    pub(crate) fn bug_annotation_only_update_reply(&self) -> bool {
        self.has(Quirk::AnnotationOnlyUpdateReply)
    }

    /// A BlueField-4 BMC serves `NvidiaChassis.Reset` on its `BlueField_0`
    /// chassis, and documents its reset types in
    /// `Oem/Nvidia/ResetActionInfo`, without advertising the action.
    pub(crate) fn bug_unadvertised_nvidia_chassis_reset(&self) -> bool {
        self.has(Quirk::UnadvertisedNvidiaChassisReset)
    }

    /// The Viking and Lenovo AMI trays accept multipart firmware uploads at
    /// `UpdateService/upload` without advertising `MultipartHttpPushUri`.
    pub(crate) fn bug_unadvertised_multipart_http_push_uri(&self) -> bool {
        self.has(Quirk::UnadvertisedMultipartHttpPushUri)
    }
}

/// Whether a resource's `Manufacturer` names a Lite-On device.
fn is_liteon(manufacturer: Option<&str>) -> bool {
    manufacturer
        .is_some_and(|manufacturer| manufacturer.eq_ignore_ascii_case("LITE-ON TECHNOLOGY CORP."))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn quirks_of(root: &Value) -> BmcQuirks {
        BmcQuirks::classify(&RootEvidence::from_root(root))
    }

    #[test]
    #[allow(clippy::too_many_lines)] // One row per known service root.
    fn a_root_has_the_quirks_of_every_rule_it_matches() {
        let nvidia = [Quirk::SseNoMemberId, Quirk::SseMissingEventType];

        let dpu = [
            Quirk::IncompleteAccountServiceCertificateCollection,
            Quirk::DpuOemComputerSystem,
            Quirk::NullableMembers,
        ];

        for (root, expected) in [
            (
                json!({ "Vendor": "Dell" }),
                &[
                    Quirk::FwInventoryWrongReleaseDate,
                    Quirk::JobLocationInCreateResponse,
                    Quirk::ComputerSystemsWrongLastResetTime,
                    Quirk::ComputerSystemsWrongBootProgressLastStateTime,
                    Quirk::EmptyNetworkAdapterControllers,
                    Quirk::SseWrongTimestampOffset,
                    Quirk::ExpandIsNotWorkingProperly,
                ][..],
            ),
            (
                json!({ "Vendor": "HPE" }),
                &[
                    Quirk::NoAccountTypeInAccounts,
                    Quirk::RejectsWildcardEtag,
                    Quirk::SuccessAsExtendedInfoError,
                ],
            ),
            (
                json!({ "Vendor": "AMI", "RedfishVersion": "1.11.0" }),
                &[
                    Quirk::RejectsOwnEtag,
                    Quirk::InvalidContainedByFields,
                    Quirk::AnnotatedChassisCertificatesLink,
                    Quirk::MissingRootNavProperties,
                    Quirk::MissingChassisTypeField,
                    Quirk::MissingChassisNameField,
                    Quirk::MissingUpdateServiceNameField,
                    Quirk::CertificateTypeWrongPemChainCase,
                    Quirk::WrongComputerSystemMembers,
                    Quirk::WrongManagerMembers,
                    Quirk::ExpandIsNotWorkingProperly,
                    Quirk::UnadvertisedMultipartHttpPushUri,
                ],
            ),
            (
                json!({ "Vendor": "AMI", "Oem": { "Ami": { "RtpVersion": "13.09.1" } } }),
                &[Quirk::RejectsOwnEtag, Quirk::ExpandIsNotWorkingProperly],
            ),
            (
                json!({
                    "Vendor": "AMI",
                    "RedfishVersion": "1.15.1",
                    "Oem": { "Ami": { "RtpVersion": "13.06" } }
                }),
                &[Quirk::RejectsOwnEtag, Quirk::ExpandIsNotWorkingProperly],
            ),
            (
                json!({
                    "Vendor": "AMI",
                    "RedfishVersion": "1.15.1",
                    "Oem": { "Ami": { "RtpVersion": "13.03" } }
                }),
                &[Quirk::RejectsOwnEtag, Quirk::ExpandIsNotWorkingProperly],
            ),
            (json!({ "Vendor": "AMI" }), &[Quirk::RejectsOwnEtag]),
            (
                json!({ "Vendor": "Lenovo", "Oem": { "Ami": {} } }),
                &[
                    Quirk::RejectsOwnEtag,
                    Quirk::UnadvertisedMultipartHttpPushUri,
                ],
            ),
            (
                json!({ "Vendor": "Lenovo" }),
                &[
                    Quirk::PasswordExpirationWithoutSeconds,
                    Quirk::AnnotationOnlyUpdateReply,
                    Quirk::EmptyPcieInterface,
                ],
            ),
            (
                json!({ "Vendor": "NVIDIA", "Product": "VR NVL72" }),
                &[
                    Quirk::SseNoMemberId,
                    Quirk::SseMissingEventType,
                    Quirk::FilteredLogEntriesCount,
                    Quirk::SseEmptyLogEntry,
                    Quirk::SseMissingEnvelopeIds,
                    Quirk::CompositeBootOrderEntries,
                ],
            ),
            (json!({ "Vendor": "NVIDIA", "Product": "P3809" }), &nvidia),
            (
                json!({ "Vendor": "NVIDIA", "Product": "GB BMC" }),
                &[
                    Quirk::SseNoMemberId,
                    Quirk::SseMissingEventType,
                    Quirk::FilteredLogEntriesCount,
                    Quirk::ExpandIsNotWorkingProperly,
                    Quirk::IncompleteAccountServiceCertificateCollection,
                ],
            ),
            (
                json!({ "Vendor": "NVIDIA", "Product": "DGX" }),
                &[
                    Quirk::SseNoMemberId,
                    Quirk::SseMissingEventType,
                    Quirk::FilteredLogEntriesCount,
                ],
            ),
            (
                json!({ "Vendor": "Nvidia", "Product": "BlueField-3 DPU" }),
                &dpu,
            ),
            (
                json!({ "Vendor": "Nvidia", "Product": "BlueField-3 SuperNIC" }),
                &dpu,
            ),
            (
                json!({ "Vendor": "Nvidia", "Product": "BlueField-4" }),
                &[dpu.as_slice(), &[Quirk::UnadvertisedNvidiaChassisReset]].concat(),
            ),
            (
                json!({ "Vendor": "Nvidia", "Product": "B4240V" }),
                &[Quirk::UnadvertisedNvidiaChassisReset],
            ),
            (json!({ "Vendor": "Nvidia", "Product": "Other" }), &[]),
            (
                json!({ "Vendor": "Ingrasys", "Product": "IGS-VR-NVL72", "Oem": { "Ami": {} } }),
                &[Quirk::MissingComponentIntegrityTargetUriField],
            ),
            (
                json!({ "Vendor": "WIWYNN" }),
                &[Quirk::SseNoMemberId, Quirk::SseMissingEventType],
            ),
            (
                json!({ "Vendor": "Supermicro" }),
                &[
                    Quirk::AcceptedUpdateWithoutTask,
                    Quirk::AcceptedActionWithoutTask,
                    Quirk::RejectsWildcardEtag,
                    Quirk::SseTimestampWithoutOffset,
                ],
            ),
            (
                json!({ "Vendor": "Supermicro", "Product": "GB NVL" }),
                &[
                    Quirk::AcceptedUpdateWithoutTask,
                    Quirk::AcceptedActionWithoutTask,
                ],
            ),
            (
                json!({ "Vendor": "Supermicro", "Product": "GB BMC" }),
                &[
                    Quirk::AcceptedUpdateWithoutTask,
                    Quirk::AcceptedActionWithoutTask,
                ],
            ),
            (
                json!({ "Vendor": "LITE-ON Technology" }),
                &[
                    Quirk::ResetToDefaultsTypeParameter,
                    Quirk::PowerSupplyLocationIndicatorObject,
                    Quirk::PowerShelfStates,
                    Quirk::IncompleteLogEntryRead,
                ],
            ),
            (
                json!({ "RedfishVersion": "1.9.0" }),
                &[Quirk::PowerShelfStates],
            ),
            (json!({ "Vendor": "Contoso" }), &[]),
            (json!({ "Vendor": "Contoso", "Product": "VR NVL72" }), &[]),
            (json!({}), &[]),
        ] {
            let quirks = quirks_of(&root);
            assert_eq!(quirks.quirks.len(), expected.len(), "{root}: {quirks:?}");
            for quirk in expected {
                assert!(quirks.has(*quirk), "{} lacks {:?}", root, quirk);
            }
        }
    }

    #[test]
    fn a_product_keeps_the_quirks_of_its_vendor() {
        // A rule only adds, so whatever the product, an NVIDIA root keeps
        // the quirks of NVIDIA's firmware; the NVLink switch tray lacks the
        // filtered count because that quirk's rule names it.
        for product in [
            None,
            Some("VR NVL72"),
            Some("P3809"),
            Some("GB BMC"),
            Some("DGX"),
            Some("next year's"),
        ] {
            let root = json!({ "Vendor": "NVIDIA", "Product": product });
            let quirks = quirks_of(&root);
            assert!(quirks.event_service_sse_no_member_id(), "{}", root);
            assert!(quirks.event_service_sse_missing_event_type(), "{}", root);
            assert_eq!(
                quirks.bug_filtered_log_entries_count(),
                product != Some("P3809"),
                "{root}"
            );
        }
    }

    #[test]
    fn the_liteon_led_repair_follows_the_root_or_the_chassis() {
        let anonymous = quirks_of(&json!({ "RedfishVersion": "1.9.0" }));
        assert!(anonymous
            .power_supply_location_indicator_repair(Some("LITE-ON TECHNOLOGY CORP."))
            .is_some());
        assert!(anonymous
            .power_supply_location_indicator_repair(Some("ACME Corp."))
            .is_none());
        assert!(anonymous
            .power_supply_location_indicator_repair(None)
            .is_none());
        let liteon = quirks_of(&json!({ "Vendor": "LITE-ON Technology" }));
        assert!(liteon
            .power_supply_location_indicator_repair(None)
            .is_some());
    }
}
