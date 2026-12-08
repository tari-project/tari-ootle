// Copyright 2026 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import {
  useAddressBookAdd,
  useAddressBookDelete,
  useAddressBookList,
  useAddressBookUpdate,
} from "@api/hooks/useAddressBook";
import PageHeading from "@components/PageHeading";
import { StyledPaper } from "@components/StyledComponents";
import {
  Alert,
  Box,
  Button,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  IconButton,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import Grid from "@mui/material/Grid";
import { DataGrid, GridColDef, GridRenderCellParams } from "@mui/x-data-grid";
import type { AddressBookEntry } from "@tari-project/ootle-ts-bindings";
import { validateOotleAddress } from "@tari-project/ootle-ts-bindings";
import { useEffect, useRef, useState } from "react";
import { MdAdd, MdDelete, MdEdit } from "react-icons/md";
import {
  buildAddressBookUpdatePayload,
  extractAddressBookErrorMessage,
  formatAddressBookSaveError,
  type AddressBookFormState,
} from "./addressBookHelpers";

const EMPTY_FORM: AddressBookFormState = { name: "", address: "", note: "" };

export default function AddressBookPage() {
  const { data, isLoading, isError, error } = useAddressBookList();
  const addMutation = useAddressBookAdd();
  const updateMutation = useAddressBookUpdate();
  const deleteMutation = useAddressBookDelete();

  const [dialogOpen, setDialogOpen] = useState(false);
  const [editingEntry, setEditingEntry] = useState<AddressBookEntry | null>(null);
  const [form, setForm] = useState<AddressBookFormState>(EMPTY_FORM);
  const [formError, setFormError] = useState<string | null>(null);
  const [deleteConfirm, setDeleteConfirm] = useState<string | null>(null);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const mountedRef = useRef(true);
  const saveInFlightRef = useRef(false);
  const deleteInFlightRef = useRef(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const entries = data?.entries ?? [];
  const isSaving = addMutation.isPending || updateMutation.isPending;

  const openAddDialog = () => {
    setEditingEntry(null);
    setForm(EMPTY_FORM);
    setFormError(null);
    setDialogOpen(true);
  };

  const openEditDialog = (entry: AddressBookEntry) => {
    setEditingEntry(entry);
    setForm({ name: entry.name, address: entry.address, note: entry.note ?? "" });
    setFormError(null);
    setDialogOpen(true);
  };

  const openDeleteDialog = (name: string) => {
    setDeleteError(null);
    setDeleteConfirm(name);
  };

  const closeDeleteDialog = () => {
    if (deleteMutation.isPending) return;
    setDeleteConfirm(null);
    setDeleteError(null);
  };

  const handleSave = async () => {
    if (isSaving || saveInFlightRef.current) return;
    if (!form.name.trim()) {
      setFormError("Name is required");
      return;
    }
    if (!form.address.trim()) {
      setFormError("Address is required");
      return;
    }
    if (!validateOotleAddress(form.address.trim())) {
      setFormError("Invalid Ootle address");
      return;
    }

    setFormError(null);
    if (editingEntry) {
      const payload = buildAddressBookUpdatePayload(editingEntry, form);
      if (payload === null) {
        setDialogOpen(false);
        return;
      }
      saveInFlightRef.current = true;
      try {
        await updateMutation.mutateAsync(payload);
        if (mountedRef.current) {
          setDialogOpen(false);
        }
      } catch (e: unknown) {
        if (mountedRef.current) {
          setFormError(formatAddressBookSaveError(e));
        }
      } finally {
        saveInFlightRef.current = false;
      }
      return;
    }

    saveInFlightRef.current = true;
    try {
      await addMutation.mutateAsync({
        name: form.name.trim(),
        address: form.address.trim(),
        note: form.note.trim() || null,
      });
      if (mountedRef.current) {
        setDialogOpen(false);
      }
    } catch (e: unknown) {
      if (mountedRef.current) {
        setFormError(formatAddressBookSaveError(e));
      }
    } finally {
      saveInFlightRef.current = false;
    }
  };

  const handleDelete = async (name: string) => {
    if (deleteMutation.isPending || deleteInFlightRef.current) return;
    deleteInFlightRef.current = true;
    setDeleteError(null);
    try {
      await deleteMutation.mutateAsync({ name });
      if (mountedRef.current) {
        setDeleteConfirm(null);
      }
    } catch (e: unknown) {
      if (mountedRef.current) {
        setDeleteError(extractAddressBookErrorMessage(e, "Failed to delete entry"));
      }
    } finally {
      deleteInFlightRef.current = false;
    }
  };
  const columns: GridColDef[] = [
    { field: "name", headerName: "Name", flex: 1, minWidth: 120 },
    { field: "address", headerName: "Address", flex: 2, minWidth: 200 },
    { field: "note", headerName: "Note", flex: 1, minWidth: 120 },
    {
      field: "actions",
      headerName: "",
      width: 100,
      sortable: false,
      renderCell: (params: GridRenderCellParams<AddressBookEntry>) => (
        <Stack direction="row" spacing={0.5}>
          <IconButton aria-label={`Edit ${params.row.name}`} size="small" onClick={() => openEditDialog(params.row)}>
            <MdEdit />
          </IconButton>
          <IconButton
            aria-label={`Delete ${params.row.name}`}
            size="small"
            onClick={() => openDeleteDialog(params.row.name)}
            color="error"
          >
            <MdDelete />
          </IconButton>
        </Stack>
      ),
    },
  ];

  return (
    <>
      <Grid size={12}>
        <PageHeading>Address Book</PageHeading>
      </Grid>
      <Grid size={12}>
        <StyledPaper>
          <Box sx={{ display: "flex", justifyContent: "space-between", alignItems: "center", mb: 2 }}>
            <Typography variant="h6">Saved Addresses</Typography>
            <Button variant="contained" startIcon={<MdAdd />} onClick={openAddDialog}>
              Add Entry
            </Button>
          </Box>

          {isError && (
            <Alert severity="error" sx={{ mb: 2 }}>
              {extractAddressBookErrorMessage(error, "Failed to load address book entries")}
            </Alert>
          )}

          <DataGrid
            rows={entries}
            columns={columns}
            loading={isLoading}
            autoHeight
            disableRowSelectionOnClick
            pageSizeOptions={[10, 25]}
            initialState={{ pagination: { paginationModel: { pageSize: 10 } } }}
            sx={{ border: 0 }}
          />
        </StyledPaper>
      </Grid>

      {/* Add/Edit Dialog */}
      <Dialog open={dialogOpen} onClose={() => !isSaving && setDialogOpen(false)} maxWidth="sm" fullWidth>
        <DialogTitle>{editingEntry ? "Edit Entry" : "Add Entry"}</DialogTitle>
        <DialogContent>
          <Stack spacing={2} sx={{ mt: 1 }}>
            {formError && <Alert severity="error">{formError}</Alert>}
            <TextField
              label="Name"
              value={form.name}
              onChange={(e) => setForm({ ...form, name: e.target.value })}
              required
              fullWidth
            />
            <TextField
              label="Address"
              value={form.address}
              onChange={(e) => setForm({ ...form, address: e.target.value })}
              required
              fullWidth
              placeholder="otl_..."
            />
            <TextField
              label="Note (optional)"
              value={form.note}
              onChange={(e) => setForm({ ...form, note: e.target.value })}
              fullWidth
              multiline
              rows={2}
            />
          </Stack>
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setDialogOpen(false)} disabled={isSaving}>
            Cancel
          </Button>
          <Button onClick={handleSave} variant="contained" disabled={isSaving}>
            {editingEntry ? "Update" : "Add"}
          </Button>
        </DialogActions>
      </Dialog>

      {/* Delete Confirmation Dialog */}
      <Dialog open={deleteConfirm !== null} onClose={closeDeleteDialog}>
        <DialogTitle>Delete Entry</DialogTitle>
        <DialogContent>
          <Stack spacing={2}>
            {deleteError && <Alert severity="error">{deleteError}</Alert>}
            <Typography>Are you sure you want to delete &quot;{deleteConfirm}&quot; from your address book?</Typography>
          </Stack>
        </DialogContent>
        <DialogActions>
          <Button onClick={closeDeleteDialog} disabled={deleteMutation.isPending}>
            Cancel
          </Button>
          <Button
            onClick={() => deleteConfirm && handleDelete(deleteConfirm)}
            color="error"
            variant="contained"
            disabled={deleteMutation.isPending}
          >
            Delete
          </Button>
        </DialogActions>
      </Dialog>
    </>
  );
}
