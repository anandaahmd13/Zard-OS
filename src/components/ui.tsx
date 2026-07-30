import type { ButtonHTMLAttributes, PropsWithChildren, ReactNode } from "react";
import { AlertTriangle, CheckCircle2, Info, LoaderCircle, X } from "lucide-react";
import { useWorkspace } from "../store/workspace";

interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  tone?: "default" | "primary" | "danger" | "ghost";
  icon?: ReactNode;
  busy?: boolean;
}

export function Button({ tone = "default", icon, busy, children, className = "", disabled, ...props }: ButtonProps) {
  return (
    <button className={`button button-${tone} ${className}`} disabled={disabled || busy} {...props}>
      {busy ? <LoaderCircle size={14} className="spin" /> : icon}
      {children}
    </button>
  );
}

interface IconButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  label: string;
  active?: boolean;
}

export function IconButton({ label, active, className = "", children, ...props }: IconButtonProps) {
  return <button className={`icon-button ${active ? "active" : ""} ${className}`} aria-label={label} title={label} {...props}>{children}</button>;
}

export function Modal({ title, description, onClose, children, footer }: PropsWithChildren<{ title: string; description?: string; onClose: () => void; footer?: ReactNode }>) {
  return (
    <div className="modal-backdrop" role="presentation" onMouseDown={(event) => event.target === event.currentTarget && onClose()}>
      <section className="modal" role="dialog" aria-modal="true" aria-label={title}>
        <header className="modal-header">
          <div><h2>{title}</h2>{description && <p>{description}</p>}</div>
          <IconButton label="Close" onClick={onClose}><X size={17} /></IconButton>
        </header>
        <div className="modal-body">{children}</div>
        {footer && <footer className="modal-footer">{footer}</footer>}
      </section>
    </div>
  );
}

export function Field({ label, hint, children }: PropsWithChildren<{ label: string; hint?: string }>) {
  return <label className="field"><span className="field-label">{label}</span>{children}{hint && <small>{hint}</small>}</label>;
}

export function EmptyMessage({ icon, title, detail, action }: { icon: ReactNode; title: string; detail: string; action?: ReactNode }) {
  return <div className="empty-message"><div className="empty-icon">{icon}</div><h2>{title}</h2><p>{detail}</p>{action}</div>;
}

export function Toasts() {
  const toasts = useWorkspace((state) => state.toasts);
  const dismiss = useWorkspace((state) => state.dismissToast);
  return <div className="toast-stack" aria-live="polite">{toasts.map((toast) => {
    const Icon = toast.tone === "error" ? AlertTriangle : toast.tone === "success" ? CheckCircle2 : Info;
    return <div key={toast.id} className={`toast toast-${toast.tone}`}><Icon size={16} /><span>{toast.message}</span><IconButton label="Dismiss" onClick={() => dismiss(toast.id)}><X size={14} /></IconButton></div>;
  })}</div>;
}
