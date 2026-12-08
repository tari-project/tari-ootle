//  Copyright 2022. The Tari Project
//
//  Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//  following conditions are met:
//
//  1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
//  disclaimer.
//
//  2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//  following disclaimer in the documentation and/or other materials provided with the distribution.
//
//  3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//  products derived from this software without specific prior written permission.
//
//  THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//  INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//  DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//  SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//  SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//  WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
//  USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

import Alert from "@mui/material/Alert";
import Box from "@mui/material/Box";
import Button from "@mui/material/Button";
import Chip from "@mui/material/Chip";
import CircularProgress from "@mui/material/CircularProgress";
import TextField from "@mui/material/TextField";
import Typography from "@mui/material/Typography";
import { GetNetworkInfoResponse } from "@tari-project/ootle-ts-bindings";
import { indexerGetNetworkInfo, settingsSet } from "@utils/json_rpc";
import React, { useEffect, useState } from "react";
import { Form } from "react-router-dom";
import { validateIndexerUrl } from "./indexerSettingsHelpers";

interface IndexerStatusProps {
  indexerUrl: string;
  walletNetwork: string;
}

function IndexerStatus({ indexerUrl, walletNetwork }: IndexerStatusProps) {
  const [loading, setLoading] = useState(false);
  const [info, setInfo] = useState<GetNetworkInfoResponse | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!indexerUrl) return;
    let cancelled = false;
    setLoading(true);
    setInfo(null);
    setError(null);
    indexerGetNetworkInfo(indexerUrl)
      .then((res) => {
        if (cancelled) return;
        setInfo(res);
        setError(null);
      })
      .catch((e) => {
        if (cancelled) return;
        setError(e instanceof Error ? e.message : "Cannot connect to indexer");
        setInfo(null);
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [indexerUrl]);

  if (!indexerUrl) return null;

  if (loading) {
    return (
      <Box style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 8 }}>
        <CircularProgress size={14} />
        <Typography variant="caption" color="text.secondary">
          Checking connection…
        </Typography>
      </Box>
    );
  }

  if (error) {
    return (
      <Alert severity="error" style={{ marginTop: 8 }}>
        Cannot connect to indexer: {error}
      </Alert>
    );
  }

  if (info) {
    const networkMismatch = walletNetwork && info.network !== walletNetwork;
    return (
      <Box style={{ marginTop: 8, display: "flex", flexDirection: "column", gap: 4 }}>
        {networkMismatch && (
          <Alert severity="warning">
            Network mismatch: wallet is on <strong>{walletNetwork}</strong> but indexer is on{" "}
            <strong>{info.network}</strong>
          </Alert>
        )}
        <Typography variant="caption" color="text.secondary">
          Network: <strong>{info.network}</strong> &nbsp;·&nbsp; Epoch: <strong>{info.epoch}</strong>
        </Typography>
      </Box>
    );
  }

  return null;
}

interface IndexerSettingsProps {
  indexerUrls: string[];
  activeUrl: string;
  walletNetwork: string;
  disabled?: boolean;
  onSaved: () => void;
}

function IndexerSettings({ indexerUrls, activeUrl, walletNetwork, disabled = false, onSaved }: IndexerSettingsProps) {
  const [inputUrl, setInputUrl] = useState("");
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const trimmedInput = inputUrl.trim();
  const validationError = trimmedInput ? validateIndexerUrl(trimmedInput, indexerUrls) : null;

  const save = async (urls: string[]) => {
    setSaving(true);
    try {
      await settingsSet({ indexer_url: null, indexer_urls: urls, advanced_ui_features: null, claimed_accounts: null });
      setSaveError(null);
      onSaved();
      return true;
    } catch (e) {
      setSaveError(e instanceof Error ? e.message : "Failed to save indexer URLs");
      return false;
    } finally {
      setSaving(false);
    }
  };

  const onInputChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    setInputUrl(e.target.value);
    setSaveError(null);
  };

  const onAdd = async (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (disabled || saving || !trimmedInput || validationError) return;
    if (await save([...indexerUrls, trimmedInput])) {
      setInputUrl("");
    }
  };

  const onRemove = (url: string) => {
    if (disabled || saving) return;
    void save(indexerUrls.filter((u) => u !== url));
  };

  return (
    <Box style={{ display: "flex", flexDirection: "column", gap: 16, width: "100%" }}>
      <Typography variant="caption" color="text.secondary">
        The wallet uses one indexer at a time, chosen at random at startup, and moves to the next one if it stops
        responding.
      </Typography>
      {indexerUrls.length === 0 && (
        <Alert severity="warning" style={{ width: "100%" }}>
          No Indexer Set
        </Alert>
      )}
      {indexerUrls.map((url) => (
        <Box key={url} style={{ width: "100%" }}>
          <Box className="flex-container" style={{ justifyContent: "space-between", alignItems: "center" }}>
            <Box style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
              <Typography variant="body2" style={{ overflowWrap: "anywhere" }}>
                {url}
              </Typography>
              {url === activeUrl && <Chip label="In use" size="small" color="success" />}
            </Box>
            <Button
              variant="outlined"
              color="error"
              size="small"
              disabled={disabled || saving || indexerUrls.length < 2}
              title={indexerUrls.length < 2 ? "The wallet needs at least one indexer" : undefined}
              onClick={() => onRemove(url)}
            >
              Remove
            </Button>
          </Box>
          <IndexerStatus indexerUrl={url} walletNetwork={walletNetwork} />
        </Box>
      ))}
      <Form
        onSubmit={onAdd}
        className="flex-container"
        style={{ alignItems: "flex-start", flexDirection: "column", width: "100%" }}
      >
        <Box className="flex-container" style={{ alignItems: "center", width: "100%" }}>
          <TextField
            name="indexer_url"
            label="Add indexer url"
            value={inputUrl}
            onChange={onInputChange}
            size="small"
            style={{ flexGrow: 1 }}
            disabled={disabled || saving}
            error={!!validationError}
            helperText={validationError ?? " "}
          />
          <Button variant="contained" type="submit" disabled={disabled || saving || !trimmedInput || !!validationError}>
            Add Indexer
          </Button>
        </Box>
      </Form>
      {saveError && (
        <Alert severity="error" style={{ width: "100%" }}>
          {saveError}
        </Alert>
      )}
    </Box>
  );
}

export default IndexerSettings;
