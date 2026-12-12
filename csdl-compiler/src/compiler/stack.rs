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

use crate::compiler::Compiled;
use crate::compiler::QualifiedName;
use crate::compiler::TypeDefinition;
use crate::compiler::TypeInfo;

/// The type a frame is currently compiling; a recursive reference to it
/// must terminate instead of compiling it again. What termination means
/// differs by class: entities are referenced by link, so the reference
/// just resolves to the name, while complex types embed by value, so a
/// reference needs provisional type info and a single-valued edge is
/// refused as unrepresentable.
#[derive(Clone, Copy)]
enum InProgress<'a> {
    Entity(QualifiedName<'a>),
    Complex(QualifiedName<'a>),
}

/// Compilation stack. Created when recursing to compile nested types.
///
/// Note: never return `Stack` frames from helper functions. Instead,
/// functions should create a frame (if needed) and return `Compiled`
/// via `done()`.
#[derive(Default)]
pub struct Stack<'a, 'stack> {
    parent: Option<&'stack Self>,
    in_progress: Option<InProgress<'a>>,
    current: Compiled<'a>,
}

impl<'a, 'stack> Stack<'a, 'stack> {
    /// Create a new stack frame with `self` as parent. Frames maintain
    /// their own mutable `current` compiled data while still allowing
    /// lookups in parent frames.
    #[must_use]
    pub fn new_frame(&'stack self) -> Self {
        Self {
            parent: Some(self),
            in_progress: None,
            current: Compiled::default(),
        }
    }

    /// Track the entity type being compiled to avoid cycles caused by
    /// navigation-property references.
    #[must_use]
    pub const fn with_entity_type(mut self, name: QualifiedName<'a>) -> Self {
        self.in_progress = Some(InProgress::Entity(name));
        self
    }

    /// Track the complex type being compiled to avoid cycles caused by
    /// self-referential properties.
    #[must_use]
    pub const fn with_complex_type(mut self, name: QualifiedName<'a>) -> Self {
        self.in_progress = Some(InProgress::Complex(name));
        self
    }

    /// Check whether a complex type is currently being compiled in this
    /// frame or any parent frame, without crossing an entity frame: an
    /// entity is referenced by link, so a chain passing through one is
    /// not a by-value embedding and must not count as a cycle.
    #[must_use]
    pub fn compiling_complex_type(&self, qtype: QualifiedName<'a>) -> bool {
        match self.in_progress {
            Some(InProgress::Entity(_)) => false,
            Some(InProgress::Complex(v)) if v == qtype => true,
            _ => self.parent.is_some_and(|p| p.compiling_complex_type(qtype)),
        }
    }

    /// The complex type whose declaration is being compiled in the
    /// nearest enclosing frame, without crossing an entity frame. A
    /// reference to exactly this type is a direct self-reference; a
    /// reference to any farther in-progress type spans multiple types.
    #[must_use]
    pub fn nearest_complex_type(&self) -> Option<QualifiedName<'a>> {
        match self.in_progress {
            Some(InProgress::Entity(_)) => None,
            Some(InProgress::Complex(v)) => Some(v),
            None => self.parent.and_then(Self::nearest_complex_type),
        }
    }

    /// Check that entity this has been compiled or is being compiled.
    #[must_use]
    pub fn contains_entity(&self, qtype: QualifiedName<'a>) -> bool {
        self.current.entity_types.contains_key(&qtype)
            || matches!(self.in_progress, Some(InProgress::Entity(v)) if v == qtype)
            || self.parent.is_some_and(|p| p.contains_entity(qtype))
    }

    /// Check that complex type has been compiled.
    #[must_use]
    pub fn complex_type_info(&self, qtype: QualifiedName<'a>) -> Option<TypeInfo> {
        self.current
            .complex_types
            .get(&qtype)
            .map(|v| TypeInfo::complex_type(v))
            .or_else(|| self.parent.and_then(|p| p.complex_type_info(qtype)))
    }

    /// Check that type definition has been compiled.
    #[must_use]
    pub fn contains_type_definition(&self, qtype: QualifiedName<'a>) -> bool {
        self.type_definition(qtype).is_some()
    }

    pub(crate) fn type_definition(&self, qtype: QualifiedName<'a>) -> Option<&TypeDefinition<'a>> {
        self.current
            .type_definitions
            .get(&qtype)
            .or_else(|| self.parent.and_then(|parent| parent.type_definition(qtype)))
    }

    /// Check that enum type has been compiled.
    #[must_use]
    pub fn contains_enum_type(&self, qtype: QualifiedName<'a>) -> bool {
        self.current.enum_types.contains_key(&qtype)
            || self.parent.is_some_and(|p| p.contains_enum_type(qtype))
    }

    /// Merge compiled data structure to the current stack frame.
    #[must_use]
    pub fn merge(self, c: Compiled<'a>) -> Self {
        Self {
            parent: self.parent,
            in_progress: self.in_progress,
            current: self.current.merge(c),
        }
    }

    /// Complete stack frame and return collected compiled data structure.
    #[must_use]
    pub fn done(self) -> Compiled<'a> {
        self.current
    }
}
