import { useState } from "react";
import type { AuthStatusDto } from "../contracts";

interface AuthGateProps {
  mode: AuthStatusDto["mode"];
  busy: boolean;
  errorMessage: string | null;
  onLogin: (password: string) => Promise<void>;
  onBootstrap: (nonce: string) => Promise<void>;
  onRetryStatus?: () => void;
}

export function AuthGate({ mode, busy, errorMessage, onLogin, onBootstrap, onRetryStatus }: AuthGateProps) {
  const docker = mode === "docker";
  const label = docker ? "Admin Password" : "Bootstrap Nonce";
  const [validation, setValidation] = useState("");
  return <main className="auth-gate panel">
    <h1>schmoozeNET</h1>
    <p id="auth-help">{docker ? "Sign in with the admin password for this Docker deployment."
      : <>Unlock this loopback session with the nonce from <code>runtime/bootstrap.nonce</code> in your private data directory.</>}</p>
    <form aria-label={docker ? "Sign in" : "Unlock session"} onSubmit={async event => {
      event.preventDefault();
      if (busy) return;
      const form = event.currentTarget;
      const secret = String(new FormData(form).get("secret") ?? "");
      if (!secret.trim()) {
        setValidation(`Enter your ${label.toLowerCase()}.`);
        return;
      }
      setValidation("");
      form.reset();
      await (docker ? onLogin(secret) : onBootstrap(secret.trim()));
    }}>
      <label htmlFor="auth-secret">{label}</label>
      <input id="auth-secret" name="secret" type="password" aria-describedby="auth-help"
        autoComplete={docker ? "current-password" : "one-time-code"} disabled={busy}
        onChange={() => setValidation("")} />
      <button disabled={busy}>{docker ? "Sign In" : "Unlock Session"}</button>
    </form>
    {(validation || errorMessage) && <p role="alert">{validation || errorMessage}</p>}
    {onRetryStatus && <button type="button" onClick={onRetryStatus} disabled={busy}>Retry Session Check</button>}
  </main>;
}
