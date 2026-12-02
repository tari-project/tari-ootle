// Copyright 2025 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

import { APP_NAME, WebauthnProps } from "@components/auth/web_authn/Webauthn";
import Loading from "@components/Loading";
import Alert from "@mui/material/Alert";
import Box from "@mui/material/Box";
import Button from "@mui/material/Button";
import Grid from "@mui/material/Grid";
import Stack from "@mui/material/Stack";
import { useTheme } from "@mui/material/styles";
import TextField from "@mui/material/TextField";
import Typography from "@mui/material/Typography";
import { getClientInstance, webauthnFinishRegistration, webauthnStartRegistration } from "@utils/json_rpc";
import { Buffer } from "buffer";
import { FormEvent, useEffect, useRef, useState } from "react";
import { Form } from "react-router-dom";
import {
  assertWebauthnCreateSupported,
  formatWebauthnRegistrationError,
  resolveBackupPasskeyLabel,
  resolveWebauthnRpOptions,
} from "./webauthnRegistrationHelpers";

const WEBAUTHN_RP_ID = import.meta.env.VITE_DAEMON_WEBAUTHN_RP_ID || window.location.hostname;

const createCredential = async (
  rpOptions: { rpId: string; rpName: string },
  user: PublicKeyCredentialUserEntity,
  challenge: BufferSource,
  pubKeyCredParams: PublicKeyCredentialParameters[],
  excludeCredentials: PublicKeyCredentialDescriptor[] = [],
) => {
  const credentials = assertWebauthnCreateSupported(navigator.credentials);
  const publicKeyCredentialCreationOptions: PublicKeyCredentialCreationOptions = {
    rp: {
      name: rpOptions.rpName,
      id: rpOptions.rpId,
    },
    user,
    challenge,
    pubKeyCredParams,
    timeout: 60000,
    excludeCredentials,
    attestation: "none",
    extensions: {
      credProps: true,
    },
    authenticatorSelection: {
      userVerification: "required",
    },
  };
  return await credentials.create({
    publicKey: publicKeyCredentialCreationOptions,
  });
};

export async function performPasskeyRegistration(options?: {
  label?: string;
  setupToken?: string;
  updateClientToken?: boolean;
}): Promise<string | null | undefined> {
  const trimmedLabel = options?.label?.trim() || undefined;
  const trimmedSetupToken = options?.setupToken?.trim() || undefined;
  const startRegisterResponse = await webauthnStartRegistration({
    username: APP_NAME,
    label: trimmedLabel ?? null,
    setup_token: trimmedSetupToken ?? null,
  });

  if (!startRegisterResponse) {
    throw new Error("Failed to start registration");
  }

  const publicKeyOptions = startRegisterResponse.public_key as any;
  if (!publicKeyOptions) {
    throw new Error("Failed to start registration: missing public_key");
  }

  const challenge = Buffer.from(publicKeyOptions.challenge, "base64");
  // The daemon only accepts credentials signed with an algorithm it offered, so it alone chooses the list.
  const pubKeyCredParams: PublicKeyCredentialParameters[] = publicKeyOptions.pubKeyCredParams;
  if (!Array.isArray(pubKeyCredParams) || pubKeyCredParams.length === 0) {
    throw new Error("Failed to start registration: missing pubKeyCredParams");
  }
  // Passkey managers key stored passkeys on (rp id, user id). The daemon issues a fresh user id per registration,
  // which keeps passkeys for different wallets on the same host separate.
  if (!publicKeyOptions.user?.id) {
    throw new Error("Failed to start registration: missing user id");
  }
  const user: PublicKeyCredentialUserEntity = {
    id: Buffer.from(publicKeyOptions.user.id, "base64"),
    name: publicKeyOptions.user.name || APP_NAME,
    displayName: publicKeyOptions.user.displayName || APP_NAME,
  };
  const excludeCredentials: PublicKeyCredentialDescriptor[] = Array.isArray(publicKeyOptions.excludeCredentials)
    ? publicKeyOptions.excludeCredentials.map((cred: any) => ({
        type: cred.type || "public-key",
        id: Buffer.from(cred.id, "base64"),
        transports: cred.transports,
      }))
    : [];
  const regSessionId = startRegisterResponse.session_id;

  const rpOptions = resolveWebauthnRpOptions(publicKeyOptions, WEBAUTHN_RP_ID, "Tari Ootle Wallet Web UI");
  const credential = await createCredential(rpOptions, user, challenge, pubKeyCredParams, excludeCredentials);

  if (!credential) {
    throw new Error("Failed to create credential");
  }

  const { token } = await webauthnFinishRegistration({
    credential,
    session_id: regSessionId,
    setup_token: trimmedSetupToken ?? null,
  });

  if (options?.updateClientToken !== false && token) {
    const client = await getClientInstance();
    client.setToken(token);
  }

  return token;
}

function WebauthnRegistration(props: WebauthnProps) {
  const { onAuthenticated } = props;
  const theme = useTheme();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const inFlightRef = useRef(false);
  const [label, setLabel] = useState("");
  const [backupLabel, setBackupLabel] = useState("Backup Passkey");
  const [showBackupPrompt, setShowBackupPrompt] = useState(false);
  const [setupToken, setSetupToken] = useState(() => {
    const params = new URLSearchParams(window.location.search);
    return params.get("token")?.trim() || "";
  });

  useEffect(() => {
    const url = new URL(window.location.href);
    const tokenFromQuery = url.searchParams.get("token")?.trim();
    if (tokenFromQuery) {
      setSetupToken(tokenFromQuery);
      url.searchParams.delete("token");
      window.history.replaceState({}, document.title, url.pathname + url.search + url.hash);
    }
  }, []);

  const handleRegister = async (e: FormEvent) => {
    e.preventDefault();
    if (inFlightRef.current) {
      return;
    }
    const trimmedToken = setupToken.trim();
    if (!trimmedToken) {
      setError("A one-time setup token is required to register the first passkey.");
      return;
    }

    inFlightRef.current = true;
    setLoading(true);
    setError("");

    try {
      await performPasskeyRegistration({
        label,
        setupToken: trimmedToken,
        updateClientToken: true,
      });
      setShowBackupPrompt(true);
    } catch (error) {
      console.error("Error registering WebAuthn key:", error);
      setError(formatWebauthnRegistrationError(error));
    } finally {
      inFlightRef.current = false;
      setLoading(false);
    }
  };

  const handleAddBackupPasskey = async (e: FormEvent) => {
    e.preventDefault();
    if (inFlightRef.current) {
      return;
    }
    inFlightRef.current = true;
    setLoading(true);
    setError("");

    try {
      await performPasskeyRegistration({
        label: resolveBackupPasskeyLabel(backupLabel),
        updateClientToken: false,
      });
      onAuthenticated();
    } catch (error) {
      console.error("Error registering backup WebAuthn key:", error);
      setError(formatWebauthnRegistrationError(error));
    } finally {
      inFlightRef.current = false;
      setLoading(false);
    }
  };

  const loadingBar = loading ? <Loading /> : null;

  return (
    <>
      <Grid size={12}>
        <Box
          style={{
            display: "flex",
            justifyContent: "center",
            alignItems: "center",
            flexDirection: "column",
          }}
        >
          <Box sx={{ maxWidth: 480, width: "100%" }}>
            {!showBackupPrompt ? (
              <>
                <Typography
                  variant="h3"
                  style={{
                    textAlign: "center",
                  }}
                >
                  Welcome to the Tari Asset Vault
                </Typography>
                <Typography
                  variant="h5"
                  style={{
                    textAlign: "center",
                  }}
                >
                  Register your{" "}
                  <a href="https://webauthn.io/" target="_blank" rel="noreferrer">
                    passkey
                  </a>{" "}
                  to get started
                </Typography>

                <Form
                  onSubmit={handleRegister}
                  className="flex-container"
                  style={{
                    flexDirection: "column",
                    marginTop: theme.spacing(3),
                    gap: theme.spacing(2),
                  }}
                >
                  <TextField
                    label="One-time setup token"
                    placeholder="Paste setup token from wallet daemon log or setup_token file"
                    value={setupToken}
                    onChange={(e) => setSetupToken(e.target.value)}
                    required
                    fullWidth
                    size="small"
                    disabled={loading}
                  />
                  <TextField
                    label="Passkey Label (optional)"
                    placeholder="e.g. This Device"
                    value={label}
                    onChange={(e) => setLabel(e.target.value)}
                    disabled={loading}
                    size="small"
                    fullWidth
                  />
                  <Button variant="contained" type="submit" disabled={loading || !setupToken.trim()}>
                    Register
                  </Button>
                  {loadingBar}
                </Form>
              </>
            ) : (
              <>
                <Typography
                  variant="h3"
                  style={{
                    textAlign: "center",
                  }}
                >
                  Add a Backup Passkey
                </Typography>
                <Typography
                  variant="body1"
                  style={{
                    textAlign: "center",
                    marginTop: theme.spacing(1),
                  }}
                >
                  Your primary passkey is registered. Add a backup passkey now (such as a hardware security key or a
                  second device) so you can still sign in if you lose access to this authenticator. You can also manage
                  passkeys later in Settings &rarr; Passkeys.
                </Typography>

                <Form
                  onSubmit={handleAddBackupPasskey}
                  className="flex-container"
                  style={{
                    flexDirection: "column",
                    marginTop: theme.spacing(3),
                    gap: theme.spacing(2),
                  }}
                >
                  <TextField
                    label="Backup Passkey Label"
                    placeholder="e.g. YubiKey / Phone"
                    value={backupLabel}
                    onChange={(e) => setBackupLabel(e.target.value)}
                    disabled={loading}
                    size="small"
                    fullWidth
                  />
                  <Stack direction="row" spacing={2} justifyContent="center">
                    <Button variant="outlined" onClick={() => onAuthenticated()} disabled={loading}>
                      Skip for now
                    </Button>
                    <Button variant="contained" type="submit" disabled={loading}>
                      Add Backup Passkey
                    </Button>
                  </Stack>
                  {loadingBar}
                </Form>
              </>
            )}
            {error && (
              <Box
                style={{
                  marginTop: theme.spacing(2),
                  width: "100%",
                  display: "flex",
                  justifyContent: "center",
                }}
              >
                <Alert severity={"error"}>
                  <Typography variant="h6" style={{ color: "red" }}>
                    {error}
                  </Typography>
                </Alert>
              </Box>
            )}
          </Box>
        </Box>
      </Grid>
    </>
  );
}

export default WebauthnRegistration;
