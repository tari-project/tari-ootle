//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

import { Refresh } from "@mui/icons-material";
import { Box, Button, Divider, Grid, TextField, Typography } from "@mui/material";
import { useTheme } from "@mui/material/styles";
import { DataGrid, GridColDef, GridPaginationModel, GridSortModel } from "@mui/x-data-grid";
import prettyBytes from "pretty-bytes";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Link as RouterLink, useParams } from "react-router-dom";
import { client } from "../store/databases.ts";
import { buildCfQueryParams, DEFAULT_CF_SORT_MODEL, normalizeCfSortModel } from "./inspectCfHelpers.ts";

type Row = Record<string, string | object>;

interface Column {
  field: string;
  label: string;
}

interface ColumnFamilyData {
  columns: Column[];
  rows: Row[];
  total_entries: number;
  total_bytes: number;
  largest_row_size: number;
  smallest_row_size: number;
}

interface PaginationModel extends GridPaginationModel {
  query?: string;
}

function estimateWidth(labelLength: number, data: Row[], getter: (row: Row) => any): number {
  return Math.min(
    2000,
    data.reduce((acc, row) => {
      const value = getter(row);
      if (value === null || value === undefined) {
        return acc;
      }
      if (typeof value === "string") {
        return Math.max(acc, value.length * 8);
      }

      return Math.max(acc, String(value).length * 8);
    }, labelLength * 15),
  );
}

const DEFAULT_KEY_COLUMN: GridColDef<Row> = {
  field: "id",
  headerName: "Key",
  sortable: true,
};

function generateColumns(data: ColumnFamilyData): GridColDef<Row>[] {
  if (data.columns.length === 0) {
    if (data.rows.length === 0) {
      return [DEFAULT_KEY_COLUMN];
    }
    // Use the depth 1 fields
    return Object.keys(data.rows[0]).map((key) => {
      const getter = valueGetter(key);
      return {
        field: key,
        headerName: key,
        sortable: key === "id",
        valueGetter: (_, val) => getter(val),
        // Try roughly estimating the width of the column based on the length of the data
        width: estimateWidth(key.length, data.rows, getter),
      };
    });
  }

  const cols = data.columns.map((col) => {
    const getter = valueGetter(col.field);
    const labelLength = col.label.length;
    return {
      field: col.field,
      headerName: col.label,
      sortable: false,
      valueGetter: (_, val) => getter(val),
      // Try roughly estimating the width of the column based on the length of the data
      width: estimateWidth(labelLength, data.rows, getter),
    } as GridColDef<Row>;
  });

  return [
    {
      field: "id",
      headerName: "Key",
      sortable: true,
    },
    ...cols,
  ];
}

export default function InspectCf() {
  const { dbName, cfName } = useParams();
  return <InspectCfContent key={`${dbName ?? ""}:${cfName ?? ""}`} dbName={dbName} cfName={cfName} />;
}

function InspectCfContent({ dbName, cfName }: { dbName?: string; cfName?: string }) {
  const theme = useTheme();
  const [data, setData] = useState<ColumnFamilyData | null>(null);
  const [queryString, setQueryString] = useState<string>("");
  const [pagination, setPagination] = useState<PaginationModel>({ page: 0, pageSize: 20 });
  const [sortModel, setSortModel] = useState<GridSortModel>(DEFAULT_CF_SORT_MODEL);
  const [error, setError] = useState<string | null>(null);
  const [isLoading, setIsLoading] = useState(true);
  const requestIdRef = useRef(0);
  const isMountedRef = useRef(true);

  useEffect(() => {
    isMountedRef.current = true;
    return () => {
      isMountedRef.current = false;
    };
  }, []);

  const fetchItems = useCallback(() => {
    if (!dbName || !cfName) {
      return;
    }
    const requestId = ++requestIdRef.current;
    setError(null);
    setIsLoading(true);

    const query = buildCfQueryParams(pagination, sortModel);
    client
      .listCfItems(dbName, cfName, query)
      .then((res) => {
        if (!isMountedRef.current || requestId !== requestIdRef.current) {
          return;
        }
        setData(res);
      })
      .catch((err) => {
        if (!isMountedRef.current || requestId !== requestIdRef.current) {
          return;
        }
        setError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (!isMountedRef.current || requestId !== requestIdRef.current) {
          return;
        }
        setIsLoading(false);
      });
  }, [dbName, cfName, pagination, sortModel]);

  useEffect(() => {
    fetchItems();
  }, [fetchItems]);

  const columns = useMemo(() => (data ? generateColumns(data) : [DEFAULT_KEY_COLUMN]), [data]);
  // Following lines are here to prevent `rowCount` from being undefined during the loading
  const rowCountRef = useRef(data?.total_entries || 0);

  const rowCount = useMemo(() => {
    if (data?.total_entries !== undefined) {
      rowCountRef.current = data.total_entries;
    }
    return rowCountRef.current;
  }, [data?.total_entries]);

  return (
    <>
      <Grid size={{ xs: 12, md: 12, lg: 12 }}>
        <Box
          className="flex-container"
          style={{
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
          }}
        >
          <Typography
            variant="h4"
            style={{
              paddingBottom: theme.spacing(2),
            }}
          >
            <RouterLink to={`/databases/${encodeURIComponent(dbName ?? "")}`}>{dbName}</RouterLink> - {cfName}
            <Button
              variant="outlined"
              color="primary"
              onClick={() => fetchItems()}
              style={{ marginLeft: theme.spacing(2) }}
            >
              <Refresh />
            </Button>
            <TextField
              variant="outlined"
              size="small"
              label="Prefix key query"
              style={{ marginLeft: theme.spacing(2), width: "600px" }}
              onChange={(e) => {
                const hex = e.target.value;
                setQueryString(hex);
                setPagination((prev) => ({ ...prev, page: 0, query: hex }));
              }}
              value={queryString}
              placeholder="Enter a key prefix in hex"
            />
            <Button
              variant="outlined"
              color="secondary"
              onClick={() => {
                setQueryString("");
                setPagination((prev) => ({ ...prev, page: 0, query: "" }));
              }}
              style={{ marginLeft: theme.spacing(2) }}
              disabled={!queryString}
            >
              Clear
            </Button>
          </Typography>
        </Box>
        <Divider />
        {error && (
          <Box
            className="flex-container"
            style={{
              display: "flex",
              justifyContent: "space-between",
              alignItems: "center",
            }}
          >
            <Typography variant="h6" color="error">
              Error: {error}
            </Typography>
          </Box>
        )}
      </Grid>

      {data?.total_bytes ? (
        <Grid container spacing={12}>
          <Grid size={12}>
            <Typography variant="h6">
              Total value bytes: {prettyBytes(data.total_bytes)} (avg:{" "}
              {data.rows.length > 0 ? prettyBytes(data.total_bytes / data.rows.length) : "--"})
            </Typography>
          </Grid>
        </Grid>
      ) : null}
      {data?.rows.length && data?.largest_row_size ? (
        <Grid container spacing={12}>
          <Grid size={12}>
            <Typography variant="h6">Largest row size: {prettyBytes(data.largest_row_size)}</Typography>
          </Grid>
        </Grid>
      ) : null}
      {data?.rows.length && data?.smallest_row_size ? (
        <Grid container spacing={12}>
          <Grid size={12}>
            <Typography variant="h6">Smallest row size: {prettyBytes(data.smallest_row_size)}</Typography>
          </Grid>
        </Grid>
      ) : null}

      <Grid container spacing={3}>
        <DataGrid
          rows={data?.rows || []}
          columns={columns}
          loading={isLoading}
          rowCount={rowCount}
          paginationModel={{ page: pagination.page, pageSize: pagination.pageSize }}
          paginationMode="server"
          onPaginationModelChange={(p) => setPagination((prev) => ({ ...prev, ...p }))}
          sortingMode="server"
          sortModel={sortModel}
          onSortModelChange={(model) => {
            const next = normalizeCfSortModel(model);
            if (next[0].sort === sortModel[0]?.sort) {
              return;
            }
            setSortModel(next);
            setPagination((prev) => ({ ...prev, page: 0 }));
          }}
          sortingOrder={["desc", "asc"]}
          checkboxSelection
        />
      </Grid>
    </>
  );
}

function valueGetter(field: string) {
  return (row: any) => {
    const parts = field.split(".");
    let value = row;
    if (value === undefined || value === null) {
      return field + " null";
    }
    for (const part of parts) {
      value = value[part];
      if (value === null) {
        return "null";
      }
      if (value === undefined) {
        return `<< ${field} undefined >>`;
      }
    }

    if (typeof value === "object") {
      return JSON.stringify(value, null, 2);
    }
    return value;
  };
}
