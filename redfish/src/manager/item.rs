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

use crate::resource::ResetType;
use crate::schema::manager::Manager as ManagerSchema;
use crate::schema::manager::ManagerUpdate;
use crate::schema::manager::ResetToDefaultsType as ManagerResetToDefaultsType;
use crate::Error;
use crate::NvBmc;
use nv_redfish_core::action::Action;
use nv_redfish_core::Bmc;
use nv_redfish_core::EntityTypeRef as _;
use nv_redfish_core::ModificationResponse;
use nv_redfish_core::NavProperty;
use serde_json::json;
use std::sync::Arc;

#[cfg(feature = "manager-network-protocol")]
use super::network_protocol::ManagerNetworkProtocol;
#[cfg(feature = "ethernet-interfaces")]
use crate::ethernet_interface::EthernetInterfaceCollection;
#[cfg(feature = "host-interfaces")]
use crate::host_interface::HostInterfaceCollection;
#[cfg(feature = "log-services")]
use crate::log_service::LogService;
#[cfg(feature = "oem-ami")]
use crate::oem::ami::config_bmc::ConfigBmc as AmiConfigBmc;
#[cfg(feature = "oem-dell-attributes")]
use crate::oem::dell::attributes::DellAttributes;
#[cfg(feature = "oem-dell")]
use crate::oem::dell::DellManager;
#[cfg(feature = "oem-hpe")]
use crate::oem::hpe::manager::HpeManager;
#[cfg(feature = "oem-lenovo")]
use crate::oem::lenovo::manager::LenovoManager;
#[cfg(feature = "oem-nvidia")]
use crate::oem::nvidia::manager::NvidiaManager;
#[cfg(feature = "oem-supermicro")]
use crate::oem::supermicro::manager::SupermicroManager;
#[cfg(feature = "serial-interfaces")]
use crate::serial_interface::SerialInterfaceCollection;

/// Represents a manager (BMC) in the system.
///
/// Provides access to manager information and associated services.
pub struct Manager<B: Bmc> {
    #[allow(dead_code)] // enabled by features
    bmc: NvBmc<B>,
    data: Arc<ManagerSchema>,
}

impl<B: Bmc> Manager<B> {
    /// Create a new manager handle.
    pub(crate) async fn new(
        bmc: &NvBmc<B>,
        nav: &NavProperty<ManagerSchema>,
    ) -> Result<Self, Error<B>> {
        nav.get(bmc.as_ref())
            .await
            .map_err(Error::from)
            .map(|data| Self {
                bmc: bmc.clone(),
                data,
            })
    }

    /// Get the raw schema data for this manager.
    ///
    /// Returns an `Arc` to the underlying schema, allowing cheap cloning
    /// and sharing of the data.
    #[must_use]
    pub fn raw(&self) -> Arc<ManagerSchema> {
        self.data.clone()
    }

    /// Update this manager.
    ///
    /// # Errors
    ///
    /// Returns an error if updating or fetching the returned entity fails.
    pub async fn update(
        &self,
        update: &ManagerUpdate,
    ) -> Result<ModificationResponse<Self>, Error<B>> {
        self.bmc
            .update::<_, NavProperty<ManagerSchema>>(self.data.odata_id(), self.data.etag(), update)
            .await?
            .try_map_entity_async(|nav| async move { Self::new(&self.bmc, &nav).await })
            .await
    }

    /// Get the network protocol resource associated with this manager.
    ///
    /// Returns `Ok(None)` when the network protocol link is absent.
    ///
    /// # Errors
    ///
    /// Returns an error if fetching the network protocol resource fails.
    #[cfg(feature = "manager-network-protocol")]
    pub async fn network_protocol(&self) -> Result<Option<ManagerNetworkProtocol<B>>, Error<B>> {
        if let Some(network_protocol_ref) = &self.data.network_protocol {
            ManagerNetworkProtocol::new(&self.bmc, network_protocol_ref)
                .await
                .map(Some)
        } else {
            Ok(None)
        }
    }

    /// Reset this manager.
    ///
    /// # Errors
    ///
    /// Returns an error if the manager does not support the `Reset` action or
    /// if invoking the action fails.
    pub async fn reset(
        &self,
        reset_type: Option<ResetType>,
    ) -> Result<ModificationResponse<()>, Error<B>>
    where
        B::Error: nv_redfish_core::ActionError,
    {
        let actions = self
            .data
            .actions
            .as_ref()
            .ok_or(Error::ActionNotAvailable)?;

        if actions.reset.is_none() {
            return Err(Error::ActionNotAvailable);
        }

        actions
            .reset(self.bmc.as_ref(), reset_type)
            .await
            .map_err(Error::from)
    }

    /// Reset this manager's settings to defaults.
    ///
    /// On Lite-On power shelves the reset type is sent as
    /// `ResetToDefaultsType`, the only parameter name they accept.
    ///
    /// # Errors
    ///
    /// Returns an error if the manager does not support the `ResetToDefaults`
    /// action or if invoking the action fails.
    pub async fn reset_to_defaults(
        &self,
        reset_type: ManagerResetToDefaultsType,
    ) -> Result<ModificationResponse<()>, Error<B>>
    where
        B::Error: nv_redfish_core::ActionError,
    {
        let actions = self
            .data
            .actions
            .as_ref()
            .ok_or(Error::ActionNotAvailable)?;
        let action = actions
            .reset_to_defaults
            .as_ref()
            .ok_or(Error::ActionNotAvailable)?;

        let manufacturer = self.data.manufacturer.as_ref().and_then(Option::as_deref);
        if self
            .bmc
            .quirks
            .bug_reset_to_defaults_type_parameter(manufacturer)
        {
            return self
                .bmc
                .as_ref()
                .action::<_, ()>(
                    &Action::new(action.target.clone()),
                    &json!({ "ResetToDefaultsType": reset_type }),
                )
                .await
                .map_err(Error::from);
        }

        actions
            .reset_to_defaults(self.bmc.as_ref(), reset_type)
            .await
            .map_err(Error::from)
    }

    /// Get ethernet interfaces for this manager.
    ///
    /// Returns `Ok(None)` when the ethernet interfaces link is absent.
    ///
    /// # Errors
    ///
    /// Returns an error if fetching ethernet interfaces data fails.
    #[cfg(feature = "ethernet-interfaces")]
    pub async fn ethernet_interfaces(
        &self,
    ) -> Result<Option<EthernetInterfaceCollection<B>>, crate::Error<B>> {
        if let Some(p) = &self.data.ethernet_interfaces {
            EthernetInterfaceCollection::new(&self.bmc, p)
                .await
                .map(Some)
        } else {
            Ok(None)
        }
    }

    /// Get host interfaces for this manager.
    ///
    /// Returns `Ok(None)` when the host interfaces link is absent.
    ///
    /// # Errors
    ///
    /// Returns an error if fetching host interfaces data fails.
    #[cfg(feature = "host-interfaces")]
    pub async fn host_interfaces(
        &self,
    ) -> Result<Option<HostInterfaceCollection<B>>, crate::Error<B>> {
        if let Some(p) = &self.data.host_interfaces {
            HostInterfaceCollection::new(&self.bmc, p).await.map(Some)
        } else {
            Ok(None)
        }
    }

    /// Get serial interfaces for this manager.
    ///
    /// Returns `Ok(None)` when the serial interfaces link is absent.
    ///
    /// # Errors
    ///
    /// Returns an error if fetching serial interfaces data fails.
    #[cfg(feature = "serial-interfaces")]
    pub async fn serial_interfaces(
        &self,
    ) -> Result<Option<SerialInterfaceCollection<B>>, Error<B>> {
        if let Some(p) = &self.data.serial_interfaces {
            SerialInterfaceCollection::new(&self.bmc, p).await.map(Some)
        } else {
            Ok(None)
        }
    }

    /// Get log services for this manager.
    ///
    /// Returns `Ok(None)` when the log services link is absent.
    ///
    /// # Errors
    ///
    /// Returns an error if fetching log service data fails.
    #[cfg(feature = "log-services")]
    pub async fn log_services(&self) -> Result<Option<Vec<LogService<B>>>, crate::Error<B>> {
        if let Some(log_services_ref) = &self.data.log_services {
            let log_services_collection = log_services_ref
                .get(self.bmc.as_ref())
                .await
                .map_err(crate::Error::from)?;

            let manufacturer = self.data.manufacturer.as_ref().and_then(Option::as_deref);
            let mut log_services = Vec::new();
            for m in &log_services_collection.members {
                log_services.push(LogService::new(&self.bmc, m, manufacturer).await?);
            }

            Ok(Some(log_services))
        } else {
            Ok(None)
        }
    }

    /// Get Dell Manager attributes for this manager.
    ///
    /// Returns `Ok(None)` when the manager does not include `Oem.Dell`.
    ///
    /// # Errors
    ///
    /// Returns an error if fetching manager attributes data fails.
    #[cfg(feature = "oem-dell-attributes")]
    pub async fn oem_dell_attributes(&self) -> Result<Option<DellAttributes<B>>, Error<B>> {
        if let Some(dell) = self.oem_dell()? {
            if let Some(attributes) = dell.manager_attributes().await? {
                return Ok(Some(attributes));
            }
        }
        DellAttributes::new_fallback(&self.bmc, &self.data).await
    }

    /// Get Dell resources and OEM actions advertised by this Manager.
    ///
    /// Returns `Ok(None)` when the Manager advertises neither.
    ///
    /// # Errors
    ///
    /// Returns an error if the Dell links or actions cannot be parsed.
    #[cfg(feature = "oem-dell")]
    pub fn oem_dell(&self) -> Result<Option<DellManager<B>>, Error<B>> {
        DellManager::new(&self.bmc, &self.data)
    }

    /// Get Lenovo Manager OEM.
    ///
    /// Returns `Ok(None)` when the manager does not include `Oem.Lenovo`.
    ///
    /// # Errors
    ///
    /// Returns an error if parsing Lenovo manager OEM data fails.
    #[cfg(feature = "oem-lenovo")]
    pub fn oem_lenovo(&self) -> Result<Option<LenovoManager<B>>, Error<B>> {
        LenovoManager::new(&self.bmc, &self.data)
    }

    /// NVIDIA OEM extension
    ///
    /// Returns `Ok(None)` when the manager does not include NVIDIA OEM extension data.
    ///
    /// # Errors
    ///
    /// Returns an error if NVIDIA OEM data parsing fails.
    #[cfg(feature = "oem-nvidia")]
    pub fn oem_nvidia(&self) -> Result<Option<NvidiaManager<B>>, Error<B>> {
        self.data
            .oem
            .as_ref()
            .map_or_else(|| Ok(None), |oem| NvidiaManager::new(&self.bmc, oem))
    }

    /// Get HPE Manager OEM.
    ///
    /// Returns `Ok(None)` when the manager does not include `Oem.Hpe`.
    ///
    /// # Errors
    ///
    /// Returns an error if parsing HPE manager OEM data fails.
    #[cfg(feature = "oem-hpe")]
    pub fn oem_hpe(&self) -> Result<Option<HpeManager<B>>, Error<B>> {
        HpeManager::new(&self.bmc, &self.data)
    }

    /// Get Supermicro Manager OEM.
    ///
    /// Returns `Ok(None)` when the manager does not include `Oem.Supermicro`.
    ///
    /// # Errors
    ///
    /// Returns an error if parsing Supermicro manager OEM data fails.
    #[cfg(feature = "oem-supermicro")]
    pub fn oem_supermicro(&self) -> Result<Option<SupermicroManager<B>>, Error<B>> {
        SupermicroManager::new(&self.bmc, &self.data)
    }

    /// Get AMI Manager ConfigBMC OEM extension.
    ///
    /// Returns `Ok(None)` when the manager does not include `Oem.Ami` or `Oem.ConfigBMC`.
    ///
    /// # Errors
    ///
    /// Returns an error if retrieving BMC config data fails.
    #[cfg(feature = "oem-ami")]
    pub async fn oem_ami_config_bmc(&self) -> Result<Option<AmiConfigBmc<B>>, Error<B>> {
        AmiConfigBmc::new(&self.bmc, &self.data).await
    }
}
