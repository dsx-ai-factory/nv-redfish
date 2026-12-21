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

//! Storage subsystem and its respective properties.

use crate::computer_system::Drive;
use crate::entity_link::{EntityLink, FromLink};
use crate::patch_support::CollectionWithPatch;
use crate::schema::resource::ResourceCollection;
use crate::schema::storage::Storage as StorageSchema;
use crate::schema::storage::StorageController as EmbeddedStorageControllerSchema;
use crate::schema::storage_collection::StorageCollection as StorageCollectionSchema;
use crate::schema::storage_controller::StorageController as StorageControllerSchema;
use crate::schema::volume::Volume as VolumeSchema;
use crate::schema::volume::VolumeCreate;
use crate::schema::volume_collection::VolumeCollection as VolumeCollectionSchema;
use crate::Error;
use crate::NvBmc;
use nv_redfish_core::AsyncTask;
use nv_redfish_core::Bmc;
use nv_redfish_core::ModificationResponse;
use nv_redfish_core::NavProperty;
use nv_redfish_core::ODataId;
use nv_redfish_core::ReferenceLeaf;
use std::marker::PhantomData;
use std::sync::Arc;

#[cfg(feature = "oem-dell")]
use crate::oem::dell::DellStorageActions;

/// Link for accessing a storage controller.
pub type StorageLink<B> = EntityLink<B, StorageSchema>;

/// Represents a storage controller in a computer system.
///
/// Provides access to storage controller information and associated drives.
pub struct Storage<B: Bmc> {
    bmc: NvBmc<B>,
    data: Arc<StorageSchema>,
}

impl<B: Bmc> Storage<B> {
    /// Create a new storage handle.
    pub(crate) async fn new(
        bmc: &NvBmc<B>,
        nav: &NavProperty<StorageSchema>,
    ) -> Result<Self, Error<B>> {
        nav.get(bmc.as_ref())
            .await
            .map_err(Error::from)
            .map(|data| Self {
                bmc: bmc.clone(),
                data,
            })
    }

    /// Get the raw schema data for this storage controller.
    ///
    /// Returns an `Arc` to the underlying schema, allowing cheap cloning
    /// and sharing of the data.
    #[must_use]
    pub fn raw(&self) -> Arc<StorageSchema> {
        self.data.clone()
    }

    /// Get drives associated with this storage controller.
    ///
    /// Fetches the drive collection and returns a list of [`Drive`] handles.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The storage controller does not have drives
    /// - Fetching drive data fails
    pub async fn drives(&self) -> Result<Option<Vec<Drive<B>>>, Error<B>> {
        if let Some(drives_ref) = &self.data.drives {
            let mut drives = Vec::new();
            for d in drives_ref {
                drives.push(Drive::new(&self.bmc, d).await?);
            }

            Ok(Some(drives))
        } else {
            Ok(None)
        }
    }

    /// Get the storage controllers listed in this resource's
    /// `StorageControllers` property.
    ///
    /// Redfish deprecated this property in favor of `Controllers`, but many
    /// BMCs still embed it.  Entries are returned without a request.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StorageControllerNotExpanded`] if an entry is a
    /// reference instead of an embedded object.
    pub async fn storage_controllers(
        &self,
    ) -> Result<Option<Vec<Arc<EmbeddedStorageControllerSchema>>>, Error<B>> {
        if let Some(controllers_ref) = &self.data.storage_controllers {
            let mut controllers = Vec::with_capacity(controllers_ref.len());
            for c in controllers_ref {
                // Entries point into this resource (`...#/StorageControllers/0`),
                // so a reference cannot be fetched on its own.
                if matches!(c, NavProperty::Reference(_)) {
                    return Err(Error::StorageControllerNotExpanded(c.id().clone()));
                }
                controllers.push(c.get(self.bmc.as_ref()).await.map_err(Error::from)?);
            }
            Ok(Some(controllers))
        } else {
            Ok(None)
        }
    }

    /// Get storage controllers from the `Controllers` collection.
    ///
    /// Fetches the collection and returns a list of [`StorageController`]
    /// handles.
    ///
    /// # Errors
    ///
    /// Returns an error if fetching the collection or a member fails.
    pub async fn controllers(&self) -> Result<Option<Vec<StorageController<B>>>, Error<B>> {
        if let Some(collection_ref) = &self.data.controllers {
            let collection = collection_ref
                .get(self.bmc.as_ref())
                .await
                .map_err(Error::from)?;
            let mut controllers = Vec::with_capacity(collection.members.len());
            for m in &collection.members {
                let data = m.get(self.bmc.as_ref()).await.map_err(Error::from)?;
                controllers.push(StorageController::from_data(data));
            }
            Ok(Some(controllers))
        } else {
            Ok(None)
        }
    }

    /// Get the advertised volume collection.
    #[must_use]
    pub fn volumes(&self) -> Option<VolumeCollection<B>> {
        self.data
            .volumes
            .as_ref()
            .map(|volumes| VolumeCollection::new(&self.bmc, volumes))
    }

    /// Get Dell OEM actions advertised by this storage controller.
    ///
    /// Returns `Ok(None)` when the resource has no OEM actions object.
    ///
    /// # Errors
    ///
    /// Returns an error if Dell OEM actions cannot be parsed.
    #[cfg(feature = "oem-dell")]
    pub fn oem_dell_actions(&self) -> Result<Option<DellStorageActions<B>>, Error<B>> {
        self.data
            .actions
            .as_ref()
            .and_then(|actions| actions.oem.as_ref())
            .map(|actions| DellStorageActions::new(&self.bmc, actions))
            .transpose()
    }
}

impl<B: Bmc> FromLink<B> for Storage<B> {
    type Schema = StorageSchema;

    async fn from_link(bmc: &NvBmc<B>, nav: &NavProperty<Self::Schema>) -> Result<Self, Error<B>> {
        Self::new(bmc, nav).await
    }
}

/// A standard Redfish `StorageController` resource.
pub struct StorageController<B: Bmc> {
    data: Arc<StorageControllerSchema>,
    _marker: PhantomData<B>,
}

impl<B: Bmc> StorageController<B> {
    /// Wrap generated `StorageController` data.
    pub(crate) const fn from_data(data: Arc<StorageControllerSchema>) -> Self {
        Self {
            data,
            _marker: PhantomData,
        }
    }

    /// Get the raw `StorageController` schema.
    #[must_use]
    pub fn raw(&self) -> Arc<StorageControllerSchema> {
        self.data.clone()
    }
}

/// A standard Redfish Volume resource.
pub struct Volume<B: Bmc> {
    data: Arc<VolumeSchema>,
    _marker: PhantomData<B>,
}

impl<B: Bmc> Volume<B> {
    /// Wrap generated Volume data.
    pub(crate) const fn from_data(data: Arc<VolumeSchema>) -> Self {
        Self {
            data,
            _marker: PhantomData,
        }
    }

    /// Get the raw Volume schema.
    #[must_use]
    pub fn raw(&self) -> Arc<VolumeSchema> {
        self.data.clone()
    }
}

/// A standard Redfish Volume collection.
pub struct VolumeCollection<B: Bmc> {
    bmc: NvBmc<B>,
    id: ODataId,
}

impl<B: Bmc> VolumeCollection<B> {
    /// Create a collection handle from an advertised navigation property.
    fn new(bmc: &NvBmc<B>, collection: &NavProperty<VolumeCollectionSchema>) -> Self {
        Self {
            bmc: bmc.clone(),
            id: collection.id().clone(),
        }
    }

    /// Get the advertised collection identifier.
    #[must_use]
    pub const fn odata_id(&self) -> &ODataId {
        &self.id
    }

    /// Fetch every Volume in the collection.
    ///
    /// # Errors
    ///
    /// Returns an error if the collection or a member cannot be fetched.
    pub async fn members(&self) -> Result<Vec<Volume<B>>, Error<B>> {
        let collection = NavProperty::<VolumeCollectionSchema>::new_reference(self.id.clone())
            .get(self.bmc.as_ref())
            .await
            .map_err(Error::from)?;
        let mut volumes = Vec::with_capacity(collection.members.len());
        for member in &collection.members {
            let data = member.get(self.bmc.as_ref()).await.map_err(Error::from)?;
            volumes.push(Volume::from_data(data));
        }
        Ok(volumes)
    }

    /// Create a standard Redfish Volume.
    ///
    /// Embedded entities are used directly.  A Location-only response is
    /// resolved with a follow-up GET.  On iDRAC, which may answer with the
    /// job that builds the volume, the response is read only as a reference:
    /// a member of this collection is fetched, any other is returned as a
    /// task.
    ///
    /// # Errors
    ///
    /// Returns an error if the BMC rejects the request or a returned reference
    /// cannot be resolved.
    pub async fn create(
        &self,
        request: &VolumeCreate,
    ) -> Result<ModificationResponse<Volume<B>>, Error<B>> {
        if self.bmc.quirks.bug_job_location_in_create_response() {
            let response = self
                .bmc
                .as_ref()
                .create::<_, ReferenceLeaf>(&self.id, request)
                .await
                .map_err(Error::from)?;
            if let ModificationResponse::Entity(reference) = &response {
                let location = &reference.odata_id;
                if *location == self.id || !self.id.is_path_prefix(location) {
                    return Ok(ModificationResponse::Task(AsyncTask {
                        location: location.clone().into(),
                        retry_after: None,
                        task: None,
                    }));
                }
            }
            return response
                .try_map_entity_async(|reference| async move {
                    NavProperty::<VolumeSchema>::new_reference(reference.odata_id)
                        .get(self.bmc.as_ref())
                        .await
                        .map(Volume::from_data)
                        .map_err(Error::from)
                })
                .await;
        }
        self.bmc
            .as_ref()
            .create::<_, NavProperty<VolumeSchema>>(&self.id, request)
            .await
            .map_err(Error::from)?
            .try_map_entity_async(|nav| async move {
                nav.get(self.bmc.as_ref())
                    .await
                    .map(Volume::from_data)
                    .map_err(Error::from)
            })
            .await
    }
}

/// Storage collection.
///
/// Provides functions to access collection members.
#[cfg(feature = "storages")]
pub struct StorageCollection<B: Bmc> {
    bmc: NvBmc<B>,
    collection: Arc<StorageCollectionSchema>,
}

#[cfg(feature = "storages")]
impl<B: Bmc> StorageCollection<B> {
    /// Create a new storage collection handle.
    pub(crate) async fn new(
        bmc: &NvBmc<B>,
        nav: &NavProperty<StorageCollectionSchema>,
    ) -> Result<Self, Error<B>> {
        let collection = Self::expand_collection(bmc, nav, None, None).await?;
        Ok(Self {
            bmc: bmc.clone(),
            collection,
        })
    }

    /// Return lazy links for the storage controllers in this collection.
    ///
    /// Makes no request. Each link can be fetched or upgraded independently,
    /// allowing callers to choose their own error-handling policy without
    /// changing the eager, all-or-nothing behavior of [`Self::members`].
    #[must_use]
    pub(crate) fn member_links(&self) -> Vec<StorageLink<B>> {
        self.collection
            .members
            .iter()
            .map(|member| {
                StorageLink::new(&self.bmc, NavProperty::new_reference(member.id().clone()))
            })
            .collect()
    }

    /// List all storages available in this BMC.
    ///
    /// # Errors
    ///
    /// Returns an error if fetching storage data fails.
    pub async fn members(&self) -> Result<Vec<Storage<B>>, Error<B>> {
        let mut members = Vec::new();
        for m in &self.collection.members {
            members.push(Storage::new(&self.bmc, m).await?);
        }
        Ok(members)
    }
}

#[cfg(feature = "storages")]
impl<B: Bmc> CollectionWithPatch<StorageCollectionSchema, StorageSchema, B>
    for StorageCollection<B>
{
    fn convert_patched(
        base: ResourceCollection,
        members: Vec<NavProperty<StorageSchema>>,
    ) -> StorageCollectionSchema {
        StorageCollectionSchema {
            odata_id: base.odata_id,
            odata_etag: base.odata_etag,
            odata_type: base.odata_type,
            members_next_link: base.members_next_link,
            members_count: base.members_count,
            settings_annotations: base.settings_annotations,
            description: base.description,
            name: base.name,
            oem: base.oem,
            members,
        }
    }
}
