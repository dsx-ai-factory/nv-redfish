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

#![doc = include_str!("../README.md")]
#![deny(
    clippy::all,
    clippy::pedantic,
    clippy::nursery,
    clippy::suspicious,
    clippy::complexity,
    clippy::perf
)]
#![deny(
    clippy::absolute_paths,
    clippy::todo,
    clippy::unimplemented,
    clippy::tests_outside_test_module,
    clippy::panic,
    clippy::unwrap_used,
    clippy::unwrap_in_result,
    clippy::unused_trait_names,
    clippy::print_stdout,
    clippy::print_stderr
)]
#![deny(missing_docs)]

mod edm_guid;

/// Action-related types.
pub mod action;
/// BMC trait and credentials.
pub mod bmc;
/// Custom deserialization helpers.
pub mod deserialize;
/// Dynamic properties support.
pub mod dynamic_properties;
/// `Edm.DateTimeOffset` type.
pub mod edm_date_time_offset;
/// `Edm.Duration` type.
pub mod edm_duration;
/// `Edm.PrimitiveType` type.
pub mod edm_primitive_type;
/// Navigation property wrapper.
pub mod nav_property;
/// Type for `@odata.id` identifier.
pub mod odata;
/// Support of redfish queries
pub mod query;
pub mod raw;
pub mod repair;
/// Upload data types.
pub mod upload;

use crate::query::ExpandQuery;
use futures_core::TryStream;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::pin::Pin;
use std::time::Duration;
use std::{future::Future, sync::Arc};

#[doc(inline)]
pub use action::Action;
#[doc(inline)]
pub use action::ActionError;
#[doc(inline)]
pub use bmc::without_event_ids;
#[doc(inline)]
pub use bmc::Bmc;
#[doc(inline)]
pub use bmc::BmcError;
#[doc(inline)]
pub use bmc::BmcErrorClass;
#[doc(inline)]
pub use bmc::StreamEvent;
#[doc(inline)]
pub use deserialize::de_optional_nullable;
#[doc(inline)]
pub use deserialize::de_required_nullable;
#[doc(inline)]
pub use dynamic_properties::DynamicProperties;
#[doc(inline)]
pub use edm_date_time_offset::EdmDateTimeOffset;
#[doc(inline)]
pub use edm_duration::EdmDuration;
#[doc(inline)]
pub use edm_guid::EdmGuid;
#[doc(inline)]
pub use edm_primitive_type::EdmPrimitiveType;
#[doc(inline)]
pub use nav_property::NavProperty;
#[doc(inline)]
pub use nav_property::Reference;
#[doc(inline)]
pub use nav_property::ReferenceLeaf;
#[doc(inline)]
pub use odata::ODataETag;
#[doc(inline)]
pub use odata::ODataId;
#[doc(inline)]
pub use query::FilterQuery;
#[doc(inline)]
pub use query::ToFilterLiteral;
#[doc(inline)]
pub use raw::Raw;
#[doc(inline)]
pub use repair::DecodeError;
#[doc(inline)]
pub use repair::NoRepair;
#[doc(inline)]
pub use repair::Repair;
#[doc(inline)]
pub use repair::RepairError;
#[doc(inline)]
pub use serde_json::Value as AdditionalProperties;
#[doc(inline)]
pub use upload::DataStream;
#[doc(inline)]
pub use upload::HttpPushUriUpdateRequest;
#[doc(inline)]
pub use upload::MultipartUpdateRequest;
#[doc(inline)]
pub use upload::OemMultipartPart;
#[doc(inline)]
pub use upload::OemMultipartPartNameError;
#[doc(inline)]
pub use upload::OemMultipartPartReader;
#[doc(inline)]
pub use upload::UploadReader;
#[doc(inline)]
pub use upload::UploadStream;
/// Valid UUID used in generated Redfish request fields.
#[doc(inline)]
pub use uuid::Uuid;

/// Entity type reference trait implemented by the CSDL compiler
/// for all generated entity types and for all [`NavProperty<T>`] where
/// `T` is a struct for an entity type.
pub trait EntityTypeRef: Send + Sync + Sized {
    /// Value of `@odata.id` field of the Entity.
    fn odata_id(&self) -> &ODataId;

    /// Value of `@odata.etag` field of the Entity.
    fn etag(&self) -> Option<&ODataETag>;

    /// Refresh the entity by fetching it again from the BMC.
    fn refresh<B: Bmc>(&self, bmc: &B) -> impl Future<Output = Result<Arc<Self>, B::Error>> + Send
    where
        Self: for<'de> Deserialize<'de> + 'static,
    {
        bmc.get::<Self>(self.odata_id())
    }
}

/// Borrowed fields of a single Redfish collection page.
pub struct CollectionInfo<'a, M> {
    /// The collection's `@odata.type`.
    pub odata_type: &'a str,
    /// Members returned on this page, in response order.
    pub members: &'a [M],
    /// Reported total across all pages (`Members@odata.count`), if present.
    pub members_count: Option<u64>,
    /// The server-provided `Members@odata.nextLink`, if present.
    pub next_link: Option<&'a ODataId>,
}

/// A generated Redfish resource collection representing one response page.
pub trait CollectionPage: EntityTypeRef {
    /// The navigation property for an individual member.
    type Member: Send + Sync;

    /// Borrow this page's fields without fetching subsequent pages.
    fn collection_info(&self) -> CollectionInfo<'_, Self::Member>;
}

/// Defines entity types that support `$expand` via query parameters.
pub trait Expandable: EntityTypeRef + for<'de> Deserialize<'de> + 'static {
    /// Expand the entity according to the provided query.
    fn expand<B: Bmc>(
        &self,
        bmc: &B,
        query: ExpandQuery,
    ) -> impl Future<Output = Result<Arc<Self>, B::Error>> + Send {
        bmc.expand::<Self>(self.odata_id(), query)
    }
}

/// Boxed fallible stream used by BMC streaming APIs.
pub type BoxTryStream<T, E> =
    Pin<Box<dyn TryStream<Ok = T, Error = E, Item = Result<T, E>> + Send>>;

/// Location of an asynchronous task monitor.
///
/// Wraps the `Location` returned for an operation that is completing
/// asynchronously.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct AsyncTaskLocation(
    /// `OData` URI returned in the async response `Location` header.
    pub ODataId,
);

impl From<ODataId> for AsyncTaskLocation {
    fn from(value: ODataId) -> Self {
        Self(value)
    }
}

/// Outcome of a mutating Redfish operation that can complete asynchronously.
#[derive(Debug, Clone)]
pub struct AsyncTask {
    /// Location to use for polling completion.
    pub location: AsyncTaskLocation,

    /// Recommended duration to wait before polling again.
    pub retry_after: Option<Duration>,

    /// The `Task` resource the `202 Accepted` body represents, if it had
    /// one. It can be read after the task monitor is gone.
    pub task: Option<ODataId>,
}

/// Outcome of a mutating Redfish operation.
#[must_use = "mutating Redfish responses may contain an asynchronous task handle"]
#[derive(Debug)]
pub enum ModificationResponse<T> {
    /// Request completed synchronously.
    Entity(T),

    /// Request is completing asynchronously with the provided task location.
    Task(AsyncTask),

    /// Request completed synchronously with a success message body.
    Message(serde_json::Value),

    /// Request completed successfully with no response body.
    Empty,
}

impl<T> ModificationResponse<T> {
    /// Maps an entity outcome while preserving task, message, and empty outcomes.
    pub fn map_entity<U, F>(self, f: F) -> ModificationResponse<U>
    where
        F: FnOnce(T) -> U,
    {
        match self {
            Self::Entity(entity) => ModificationResponse::Entity(f(entity)),
            Self::Task(task) => ModificationResponse::Task(task),
            Self::Message(message) => ModificationResponse::Message(message),
            Self::Empty => ModificationResponse::Empty,
        }
    }

    /// Maps an entity outcome with a fallible function while preserving task,
    /// message, and empty outcomes.
    ///
    /// # Errors
    ///
    /// Returns the error produced by `f` when this response contains an entity.
    pub fn try_map_entity<U, E, F>(self, f: F) -> Result<ModificationResponse<U>, E>
    where
        F: FnOnce(T) -> Result<U, E>,
    {
        match self {
            Self::Entity(entity) => f(entity).map(ModificationResponse::Entity),
            Self::Task(task) => Ok(ModificationResponse::Task(task)),
            Self::Message(message) => Ok(ModificationResponse::Message(message)),
            Self::Empty => Ok(ModificationResponse::Empty),
        }
    }

    /// Asynchronously maps an entity outcome with a fallible function while
    /// preserving task, message, and empty outcomes.
    ///
    /// # Errors
    ///
    /// Returns the error produced by `f` when this response contains an entity.
    pub async fn try_map_entity_async<U, E, F, Fut>(
        self,
        f: F,
    ) -> Result<ModificationResponse<U>, E>
    where
        F: FnOnce(T) -> Fut,
        Fut: Future<Output = Result<U, E>>,
    {
        match self {
            Self::Entity(entity) => f(entity).await.map(ModificationResponse::Entity),
            Self::Task(task) => Ok(ModificationResponse::Task(task)),
            Self::Message(message) => Ok(ModificationResponse::Message(message)),
            Self::Empty => Ok(ModificationResponse::Empty),
        }
    }
}

/// Redfish session creation returns the session resource in the response body,
/// the authentication token in the `X-Auth-Token` header, and the session URI in
/// the `Location` header.
pub struct SessionCreateResponse<T> {
    /// Created session entity.
    pub entity: T,
    /// Authentication token from `X-Auth-Token`.
    pub auth_token: String,
    /// Session resource URI from `Location`.
    pub location: ODataId,
}

impl<T: fmt::Debug> fmt::Debug for SessionCreateResponse<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionCreateResponse")
            .field("entity", &self.entity)
            .field("auth_token", &"[REDACTED]")
            .field("location", &self.location)
            .finish()
    }
}

/// This trait is assigned to the collections that are marked as
/// creatable in the CSDL specification.
pub trait Creatable<V: Send + Sync + Serialize, R: Send + Sync + for<'de> Deserialize<'de>>:
    EntityTypeRef
{
    /// Create an entity using `create` as payload.
    fn create<B: Bmc>(
        &self,
        bmc: &B,
        create: &V,
    ) -> impl Future<Output = Result<ModificationResponse<R>, B::Error>> + Send {
        bmc.create::<V, R>(self.odata_id(), create)
    }
}

/// This trait is assigned to entity types that are marked as
/// updatable in the CSDL specification.
pub trait Updatable<V: Sync + Send + Serialize>: EntityTypeRef + for<'de> Deserialize<'de> {
    /// Update an entity using `update` as payload.
    fn update<B: Bmc>(
        &self,
        bmc: &B,
        update: &V,
    ) -> impl Future<Output = Result<ModificationResponse<Self>, B::Error>> + Send {
        bmc.update::<V, Self>(self.odata_id(), self.etag(), update)
    }
}

/// This trait is assigned to entity types that are marked as
/// deletable in the CSDL specification.
pub trait Deletable: EntityTypeRef + for<'de> Deserialize<'de> {
    /// Delete current entity.
    fn delete<B: Bmc>(
        &self,
        bmc: &B,
    ) -> impl Future<Output = Result<ModificationResponse<Self>, B::Error>> + Send {
        bmc.delete::<Self>(self.odata_id())
    }
}

/// Supports the `@Redfish.Settings` workflow on updatable entity types.
pub trait RedfishSettings<E: EntityTypeRef>: Sized {
    /// Return a typed reference to the settings resource.
    /// Inline settings objects are also returned as references to their identifiers.
    fn settings_object(&self) -> Option<NavProperty<E>>;
}

/// Trait for converting enum variants to `snake_case` strings
pub trait ToSnakeCase {
    /// Convert this enum variant to a `snake_case` string
    fn to_snake_case(&self) -> &'static str;
}

/// Trait for types that can be used as filter properties in `OData` queries
pub trait FilterProperty {
    /// Returns the `OData` property path for this property
    fn property_path(&self) -> &str;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_entity(
        response: ModificationResponse<u32>,
        expected: u32,
    ) -> Result<(), &'static str> {
        let ModificationResponse::Entity(value) = response else {
            return Err("expected an entity response");
        };

        assert_eq!(value, expected);

        Ok(())
    }

    fn assert_task<T>(response: ModificationResponse<T>) -> Result<(), &'static str> {
        let ModificationResponse::Task(task) = response else {
            return Err("expected a task response");
        };

        assert_eq!(
            task.location.0.to_string(),
            "/redfish/v1/TaskService/Tasks/1"
        );

        Ok(())
    }

    fn assert_message<T>(response: ModificationResponse<T>) -> Result<(), &'static str> {
        let ModificationResponse::Message(message) = response else {
            return Err("expected a message response");
        };

        assert_eq!(message, serde_json::json!({"code": "Base.1.18.Success"}));

        Ok(())
    }

    fn assert_empty<T>(response: ModificationResponse<T>) -> Result<(), &'static str> {
        if !matches!(response, ModificationResponse::Empty) {
            return Err("expected an empty response");
        }

        Ok(())
    }

    fn task_response() -> ModificationResponse<()> {
        ModificationResponse::Task(AsyncTask {
            location: ODataId::from("/redfish/v1/TaskService/Tasks/1".to_string()).into(),
            retry_after: None,
            task: None,
        })
    }

    fn message_response() -> ModificationResponse<()> {
        ModificationResponse::Message(serde_json::json!({"code": "Base.1.18.Success"}))
    }

    #[test]
    fn map_entity_maps_entity_and_preserves_task_message_and_empty() -> Result<(), &'static str> {
        assert_entity(
            ModificationResponse::Entity(21_u32).map_entity(|value| value * 2),
            42,
        )?;

        assert_task(task_response().map_entity(|()| 42_u32))?;
        assert_message(message_response().map_entity(|()| 42_u32))?;
        assert_empty(ModificationResponse::<()>::Empty.map_entity(|()| 42_u32))?;

        Ok(())
    }

    #[test]
    fn try_map_entity_maps_entity_and_propagates_error() -> Result<(), &'static str> {
        assert_entity(
            ModificationResponse::Entity(21_u32).try_map_entity(|value| Ok(value * 2))?,
            42,
        )?;

        let error = ModificationResponse::Entity(21_u32)
            .try_map_entity(|_| Err::<u32, _>("mapping failed"));

        assert!(matches!(error, Err("mapping failed")));

        Ok(())
    }

    #[test]
    fn try_map_entity_preserves_task_message_and_empty() -> Result<(), &'static str> {
        assert_task(task_response().try_map_entity(|()| Ok::<u32, &'static str>(42))?)?;
        assert_message(message_response().try_map_entity(|()| Ok::<u32, &'static str>(42))?)?;

        assert_empty(
            ModificationResponse::<()>::Empty.try_map_entity(|()| Ok::<u32, &'static str>(42))?,
        )?;

        Ok(())
    }

    #[tokio::test]
    async fn try_map_entity_async_maps_entity_and_preserves_task_message_and_empty(
    ) -> Result<(), &'static str> {
        assert_entity(
            ModificationResponse::Entity(21_u32)
                .try_map_entity_async(|value| async move { Ok(value * 2) })
                .await?,
            42,
        )?;

        assert_task(
            task_response()
                .try_map_entity_async(|()| async { Ok::<u32, &'static str>(42) })
                .await?,
        )?;

        assert_message(
            message_response()
                .try_map_entity_async(|()| async { Ok::<u32, &'static str>(42) })
                .await?,
        )?;

        assert_empty(
            ModificationResponse::<()>::Empty
                .try_map_entity_async(|()| async { Ok::<u32, &'static str>(42) })
                .await?,
        )?;

        Ok(())
    }

    #[tokio::test]
    async fn try_map_entity_async_propagates_mapper_error() {
        let response = ModificationResponse::Entity(21_u32);

        let mapped = response
            .try_map_entity_async(|_| async { Err::<u32, _>("mapping failed") })
            .await;

        assert!(matches!(mapped, Err("mapping failed")));
    }
}
