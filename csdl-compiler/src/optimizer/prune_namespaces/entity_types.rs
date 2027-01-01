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

//! Prune entity types namespaces.

use crate::compiler::Compiled;
use crate::compiler::MapBase as _;
use crate::compiler::MapType as _;
use crate::compiler::NavProperty;
use crate::compiler::PropertiesManipulation as _;
use crate::optimizer::map_actions_after_type_replacements;
use crate::optimizer::replace;
use crate::optimizer::Config;

pub fn prune<'a>(input: Compiled<'a>, _config: &Config) -> Compiled<'a> {
    let replacements = super::prune_namepaces_replacements(|| input.entity_types.keys().copied());
    let map_nav_prop = |p: NavProperty<'a>| p.map_type(|t| replace(&t, &replacements));
    Compiled {
        entity_types: input
            .entity_types
            .into_iter()
            .map(|(name, mut ct)| {
                let new_name = *replacements.get(&name).map_or(&name, |v| v);
                ct.name = new_name;
                (
                    new_name,
                    ct.map_nav_properties(map_nav_prop)
                        .map_base(|base| replace(&base, &replacements)),
                )
            })
            .collect(),
        excerpt_copies: input
            .excerpt_copies
            .into_iter()
            .map(|(name, copies)| {
                let new_name = *replacements.get(&name).map_or(&name, |v| v);
                (new_name, copies)
            })
            .collect(),
        creatable_entity_types: input
            .creatable_entity_types
            .into_iter()
            .map(|name| replace(&name, &replacements))
            .collect(),
        complex_types: input
            .complex_types
            .into_iter()
            .map(|(name, v)| (name, v.map_nav_properties(map_nav_prop)))
            .collect(),
        annotations: input.annotations.map_type(|t| replace(&t, &replacements)),
        actions: map_actions_after_type_replacements(input.actions, &replacements),
        enum_types: input.enum_types,
        type_definitions: input.type_definitions,
    }
}
