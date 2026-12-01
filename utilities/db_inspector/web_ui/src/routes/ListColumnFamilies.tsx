//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

import { Box, Button, Divider, Grid, Typography } from "@mui/material";
import { useTheme } from "@mui/material/styles";
import { DataGrid, GridSortModel } from "@mui/x-data-grid";
import prettyBytes from "pretty-bytes";
import { useEffect, useState } from "react";
import { Link as RouterLink, useParams } from "react-router-dom";
import { useDatabaseCfsList } from "../store/databases.ts";

function formatBytes(value: number): string {
  return Number.isFinite(value) && value >= 0 ? prettyBytes(value) : "--";
}

export default function ListColumnFamilies() {
  const theme = useTheme();
  const { dbName } = useParams();
  const [selectedCf, setSelectedCf] = useState<string | number | null>(null);
  const [sortModel, setSortModel] = useState<GridSortModel>([{ field: "name", sort: "asc" }]);

  useEffect(() => {
    setSelectedCf(null);
  }, [dbName]);

  const { data, isLoading, error } = useDatabaseCfsList(dbName || "<NOTHING>");

  if (error) {
    return (
      <div>
        <p>Error loading column families: {error.message}</p>
      </div>
    );
  }

  if (isLoading || !data) {
    return <div>Loading...</div>;
  }

  const cfs = data.cfs;
  const cfNames = data.cf_names;
  const dirSize = data.dir_size;
  const totalBytes = cfs.reduce((acc, cf: any) => acc + cf.total_entries_bytes, 0);
  const inspectPath =
    dbName && selectedCf !== null
      ? `/databases/${encodeURIComponent(dbName)}/column-families/${encodeURIComponent(String(selectedCf))}`
      : "#";

  const cols = [
    {
      field: "name",
      headerName: "Name",
      width: 200,
    },
    {
      field: "num_entries",
      headerName: "# Entries",
      width: 200,
    },
    {
      field: "total_entries_bytes",
      headerName: "Total Bytes",
      width: 400,
      valueFormatter: (_n: unknown, value: any) => {
        const bytes = value.total_entries_bytes;
        if (!Number.isFinite(value.num_entries) || value.num_entries <= 0) {
          return `${formatBytes(bytes)} (avg: --)`;
        }
        return `${formatBytes(bytes)} (avg: ${formatBytes(bytes / value.num_entries)})`;
      },
    },
  ];

  const onSelectedRowChange = (selection: string | number | null) => {
    setSelectedCf(selection);
  };

  return (
    <>
      <Grid size={{ xs: 12, md: 12, lg: 12 }}>
        <Box
          className="flex-container"
          style={{
            display: "flex",
            justifyContent: "space-between",
            alignItems: "left",
          }}
        >
          <Typography variant="h4" style={{ paddingBottom: theme.spacing(2) }}>
            {dbName} - Select Column Family
            <Button
              style={{ margin: theme.spacing(2) }}
              variant="contained"
              color="primary"
              component={RouterLink}
              to={inspectPath}
              disabled={!dbName || selectedCf === null}
            >
              Inspect
            </Button>
          </Typography>
        </Box>
        <Divider />
      </Grid>
      <Grid size={{ xs: 12, md: 12, lg: 12 }}>
        <DataGrid
          rows={cfNames.map((name) => ({ name }))}
          columns={[
            {
              field: "name",
              headerName: "Name",
              width: 400,
            },
          ]}
          getRowId={(row) => row.name}
          initialState={{
            pagination: {
              paginationModel: {
                pageSize: 20,
              },
            },
          }}
          sortModel={sortModel}
          onSortModelChange={setSortModel}
          sortingOrder={["desc", "asc", null]}
          disableMultipleRowSelection
          onRowSelectionModelChange={(selections) => {
            const first = selections.ids.values().next().value;
            onSelectedRowChange(first ?? null);
          }}
          checkboxSelection
        />
      </Grid>

      <Grid size={{ xs: 12, md: 12, lg: 12 }}>
        <DataGrid rows={cfs} columns={cols} getRowId={(row) => row.name} disableRowSelectionOnClick />
      </Grid>
      <Grid container spacing={3}>
        <Grid size={{ xs: 12, md: 12, lg: 12 }}>
          <Typography variant="h6" style={{ paddingBottom: theme.spacing(2) }}>
            Total Bytes: {formatBytes(totalBytes)}
          </Typography>
          <Typography variant="h6" style={{ paddingBottom: theme.spacing(2) }}>
            Directory Size: {formatBytes(dirSize)}
          </Typography>
        </Grid>
      </Grid>
    </>
  );
}
