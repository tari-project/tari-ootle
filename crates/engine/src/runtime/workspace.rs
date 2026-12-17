//   Copyright 2023 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::mem;

use indexmap::{IndexMap, IndexSet};
use tari_bor::Value;
use tari_engine_types::indexed_value::{IndexedValue, IndexedValueError};
use tari_ootle_transaction::args::{WorkspaceId, WorkspaceOffsetId};
use tari_template_lib::models::ProofId;

use crate::runtime::RuntimeError;

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error("Indexed value error: {0}")]
    IndexedValueError(#[from] IndexedValueError),
    #[error("Workspace ID {0} already exists in the workspace")]
    WorkspaceIdAlreadyExists(WorkspaceId),
}

/// NOTE: the collections here must be insertion-ordered rather than hashed. `take_all_proofs` drives the order in
/// which proofs are dropped, and dropping a vault-backed proof can append that vault to the substates the
/// transaction persists — whose order becomes `DiffSummary::upped` in the `TransactionReceipt`, and is hashed.
#[derive(Debug, Clone, Default)]
pub struct Workspace {
    items: IndexMap<WorkspaceId, IndexedValue>,
    proofs: IndexSet<ProofId>,
}

impl Workspace {
    pub fn get(&self, offset_id: WorkspaceOffsetId) -> Result<Option<&Value>, RuntimeError> {
        let Some(value) = self.items.get(&offset_id.id()) else {
            // if the value is not found, we return None
            return Ok(None);
        };
        let Some(offset) = offset_id.offset() else {
            // if the offset is None, we return the whole value
            return Ok(Some(value.value()));
        };
        let mut inner = value.value();
        while let Value::Tag(_, tagged) = inner {
            inner = tagged;
        }
        match inner {
            Value::Array(items) => Ok(items.get(offset)),
            Value::Map(items) => Ok(items.get(offset).map(|(_, v)| v)),
            // Unsupported value types
            _ => Ok(None),
        }
    }

    pub fn insert(&mut self, id: WorkspaceId, value: IndexedValue) -> Result<(), WorkspaceError> {
        if self.items.contains_key(&id) {
            return Err(WorkspaceError::WorkspaceIdAlreadyExists(id));
        }
        if !value.proof_ids().is_empty() {
            self.proofs.extend(value.proof_ids().iter().copied());
        }

        self.items.insert(id, value);
        Ok(())
    }

    pub fn take_all_proofs(&mut self) -> IndexSet<ProofId> {
        mem::take(&mut self.proofs)
    }

    pub fn remove_proof(&mut self, proof_id: ProofId) {
        self.proofs.shift_remove(&proof_id);
    }

    pub fn clear_items(&mut self) {
        self.items.clear();
    }

    pub fn all_ids_iter(&self) -> impl Iterator<Item = WorkspaceId> + '_ {
        self.items.keys().copied()
    }
}

#[cfg(test)]
mod tests {
    use tari_engine_types::indexed_value::IndexedValue;

    use super::*;

    #[test]
    fn tuples() {
        // create the tuple value
        let tuple = ("Foo", 32);
        let encoded_tuple = IndexedValue::from_type(&tuple).unwrap();

        // add the tuple to the workspace
        let mut workspace = Workspace::default();
        workspace.insert(1, encoded_tuple.clone()).unwrap();

        // the tuple itself can be retrieved
        let value = workspace.get(WorkspaceOffsetId::new(1)).unwrap().unwrap();
        assert_eq!(value, encoded_tuple.value());

        // each tuple item can be addresed individually
        // item 0
        let expected = IndexedValue::from_type(&tuple.0).unwrap();
        let value = workspace
            .get(WorkspaceOffsetId::new(1).with_offset(0))
            .unwrap()
            .unwrap();
        assert_eq!(value, expected.value());
        // item 1
        let expected = IndexedValue::from_type(&tuple.1).unwrap();
        let value = workspace
            .get(WorkspaceOffsetId::new(1).with_offset(1))
            .unwrap()
            .unwrap();
        assert_eq!(value, expected.value());
    }

    #[test]
    fn duplicate_workspace_id_does_not_record_proofs() {
        use tari_template_lib::models::Proof;

        let mut workspace = Workspace::default();
        let initial = IndexedValue::from_type(&"existing").unwrap();
        workspace.insert(1, initial).unwrap();

        let with_proof = IndexedValue::from_type(&Proof::from_id(ProofId::from(42))).unwrap();
        let err = workspace.insert(1, with_proof).unwrap_err();
        assert!(matches!(err, WorkspaceError::WorkspaceIdAlreadyExists(1)));
        assert!(workspace.take_all_proofs().is_empty());
    }

    #[test]
    fn tagged_array_and_map_items_are_reachable_by_offset() {
        use tari_template_lib::types::Metadata;

        let mut workspace = Workspace::default();
        let arr_items = vec![Value::Text("first".to_string()), Value::Integer(7.into())];
        let tagged_array = IndexedValue::from_value(Value::Tag(42, Box::new(Value::Array(arr_items)))).unwrap();
        let map_items = vec![(Value::Text("k".to_string()), Value::Text("mapped".to_string()))];
        let inner_tag = Value::Tag(100, Box::new(Value::Map(map_items)));
        let tagged_map = IndexedValue::from_value(Value::Tag(99, Box::new(inner_tag))).unwrap();
        let mut metadata = Metadata::new();
        metadata.insert("owner", "alice");
        let encoded_metadata = IndexedValue::from_type(&metadata).unwrap();
        let tagged_scalar = IndexedValue::from_value(Value::Tag(7, Box::new(Value::Bytes(vec![1, 2, 3])))).unwrap();

        workspace.insert(1, tagged_array.clone()).unwrap();
        workspace.insert(2, tagged_map).unwrap();
        workspace.insert(3, encoded_metadata.clone()).unwrap();
        workspace.insert(4, tagged_scalar).unwrap();

        // Without an offset, the outer Value::Tag wrapper is preserved intact.
        assert_eq!(
            workspace.get(WorkspaceOffsetId::new(1)).unwrap(),
            Some(tagged_array.value())
        );
        assert_eq!(
            workspace.get(WorkspaceOffsetId::new(3)).unwrap(),
            Some(encoded_metadata.value())
        );

        // With an offset, single and nested CBOR tags are unwrapped before indexing Array/Map.
        assert_eq!(
            workspace.get(WorkspaceOffsetId::new(1).with_offset(0)).unwrap(),
            Some(&Value::Text("first".to_string()))
        );
        assert_eq!(
            workspace.get(WorkspaceOffsetId::new(1).with_offset(1)).unwrap(),
            Some(&Value::Integer(7.into()))
        );
        assert_eq!(workspace.get(WorkspaceOffsetId::new(1).with_offset(2)).unwrap(), None);
        assert_eq!(
            workspace.get(WorkspaceOffsetId::new(2).with_offset(0)).unwrap(),
            Some(&Value::Text("mapped".to_string()))
        );
        assert_eq!(
            workspace.get(WorkspaceOffsetId::new(3).with_offset(0)).unwrap(),
            Some(&Value::Text("alice".to_string()))
        );
        // A tagged non-collection still returns None on offset lookup.
        assert_eq!(workspace.get(WorkspaceOffsetId::new(4).with_offset(0)).unwrap(), None);
    }
}
