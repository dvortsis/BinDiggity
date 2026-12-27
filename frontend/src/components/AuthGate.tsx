import { useRef, useState } from "react";
import type { AuthStatusDto } from "../contracts";

interface AuthGateProps {
  mode: AuthStatusDto["mode"];
  busy: boolean;
  errorMessage: string | null;
  onLogin: (password: string) => Promise<void>;
  onBootstrap: (nonce: string) => Promise<void>;
  onRetryStatus?: () => void;
}

export function SessionSplash({ message = "Starting." }: { message?: string }) {
  return <main className="auth-gate splash panel">
    <h1>BinDiggity</h1><p role="status">{message}</p>
    <img src="/branding/logos/splash-1600x900.webp" width="1280" height="720" alt="" />
  </main>;
}

export function SessionConnectionError({ errorMessage, onRetryStatus, busy = false }:
  { errorMessage: string; onRetryStatus: () => void; busy?: boolean }) {
  return <main className="auth-gate auth-layout panel">
    <img src="/branding/illustrations/08-connection-problem.webp" width="720" height="470" alt="" />
    <section><h1>BinDiggity</h1><p role="alert">{errorMessage}</p>
      <button disabled={busy} onClick={onRetryStatus}>Try again</button>
    </section>
  </main>;
}

export function AuthGate({ mode, busy, errorMessage, onLogin, onBootstrap, onRetryStatus }: AuthGateProps) {
  const docker = mode === "docker";
  const label = docker ? "Admin password" : "Unlock code";
  const [validation, setValidation] = useState("");
  const submitting = useRef(false);
  const [pending, setPending] = useState(false);
  const locked = busy || pending;
  return <main className="auth-gate auth-layout panel">
    <img src="/branding/illustrations/09-authentication-security.webp" width="720" height="459" alt="" />
    <section aria-busy={locked}>
    <h1>BinDiggity</h1>
    <p id="auth-help">{docker ? "Sign in with the admin password you set for this server."
      : <>Open the file <code>runtime/bootstrap.nonce</code> in your data folder and enter the code in it. It works once. Restarting BinDiggity writes a new one.</>}</p>
    <form aria-label={docker ? "Sign in" : "Unlock session"} onSubmit={async event => {
      event.preventDefault();
      if (locked || submitting.current) return;
      const form = event.currentTarget;
      const secret = String(new FormData(form).get("secret") ?? "");
      if (!secret.trim()) {
        setValidation(`Enter your ${label.toLowerCase()}.`);
        return;
      }
      setValidation("");
      form.reset();
      submitting.current = true;
      setPending(true);
      try { await (docker ? onLogin(secret) : onBootstrap(secret.trim())); }
      catch (err) { setValidation(err instanceof Error ? err.message : "The server could not be reached."); }
      finally { submitting.current = false; setPending(false); }
    }}>
      <label htmlFor="auth-secret">{label}</label>
      <input id="auth-secret" name="secret" type="password"
        aria-describedby={validation ? "auth-help auth-error" : "auth-help"}
        aria-invalid={!!validation}
        autoComplete={docker ? "current-password" : "one-time-code"} disabled={locked}
        onChange={() => setValidation("")} />
      {validation && <p id="auth-error" role="alert">{validation}</p>}
      {errorMessage && <p role="alert">{errorMessage}</p>}
      <div className="auth-actions">
        <button className="primary-btn" disabled={locked}>{docker ? "Sign in" : "Unlock"}</button>
        {onRetryStatus && <button type="button" onClick={onRetryStatus} disabled={locked}>Try again</button>}
      </div>
    </form>
    </section>
  </main>;
}
