import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import appIcon from "../assets/app-icon.png";

const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export interface TitleBarConnection {
  status: string;
  detail: string;
  warn: boolean;
  ready: boolean;
}

interface TitleBarProps {
  connection: TitleBarConnection | null;
  onOpenSettings: () => void;
  sidebarCollapsed: boolean;
  onToggleSidebar: () => void;
  split: boolean;
  canSplit: boolean;
  onToggleSplit: () => void;
}

export default function TitleBar({
  connection,
  onOpenSettings,
  sidebarCollapsed,
  onToggleSidebar,
  split,
  canSplit,
  onToggleSplit,
}: TitleBarProps) {
  const [maximized, setMaximized] = useState(false);
  const [active, setActive] = useState(true);

  useEffect(() => {
    if (!isTauri) return;
    const win = getCurrentWindow();
    let disposed = false;

    const sync = () => {
      void win.isMaximized().then((value) => {
        if (disposed) return;
        setMaximized(value);
        document.documentElement.classList.toggle("is-maximized", value);
      }).catch(() => {});
    };

    sync();
    let unlistenResize: (() => void) | undefined;
    let unlistenFocus: (() => void) | undefined;

    void win.onResized(sync).then((fn) => {
      if (disposed) fn();
      else unlistenResize = fn;
    }).catch(() => {});

    void win.onFocusChanged((event) => {
      if (!disposed) setActive(event.payload);
    }).then((fn) => {
      if (disposed) fn();
      else unlistenFocus = fn;
    }).catch(() => {});

    return () => {
      disposed = true;
      unlistenResize?.();
      unlistenFocus?.();
    };
  }, []);

  const invoke = (action: "minimize" | "toggleMaximize" | "close") => {
    if (!isTauri) return;
    const win = getCurrentWindow();
    const pending = action === "minimize"
      ? win.minimize()
      : action === "toggleMaximize"
        ? win.toggleMaximize()
        : win.close();
    void pending.catch(() => {});
  };

  return (
    <header className={`titlebar${active ? "" : " is-inactive"}`} data-tauri-drag-region>
      <div className="titlebar-brand" data-tauri-drag-region>
        <img className="brand-mark" src={appIcon} alt="" aria-hidden="true" />
        <strong>SlimSSH</strong>
        <button type="button" className="window-control sidebar-toggle" onClick={onToggleSidebar}
          aria-label={sidebarCollapsed ? "展开侧栏" : "收起侧栏"}
          title={sidebarCollapsed ? "展开侧栏" : "收起侧栏"}
          aria-expanded={!sidebarCollapsed} aria-controls="slimssh-sidebar">
          <svg viewBox="0 0 18 12" aria-hidden="true">
            <path d="M4.6 2.2 1.6 6l3 3.8" />
            <path d="M9.6 2.2 6.6 6l3 3.8" />
            <path d="M14.6 2.2 11.6 6l3 3.8" />
          </svg>
        </button>
      </div>

      <button type="button" className="window-control display-settings-toggle" onClick={onOpenSettings} aria-label="显示设置" title="显示设置" aria-haspopup="dialog">
        <svg viewBox="0 0 16 16" aria-hidden="true">
          <path d="M2 4h12M2 8h12M2 12h12M5 2.5v3M11 6.5v3M6 10.5v3" />
        </svg>
        <span>设置</span>
      </button>
      <button
        type="button"
        className="window-control split-toggle"
        aria-pressed={split}
        disabled={!canSplit}
        onClick={onToggleSplit}
        title={split ? "退出分屏" : "左右分屏"}
      >
        {split ? "退出分屏" : "左右分屏"}
      </button>
      <div className="titlebar-drag" data-tauri-drag-region />

      <div className="window-controls">
        <div className={`connection-summary titlebar-connection${connection?.warn ? " amber" : connection?.ready ? " cyan" : ""}`}>
          <span className={`summary-dot${connection?.warn ? " amber" : connection?.ready ? " cyan" : ""}`} aria-hidden="true" />
          <span>{connection ? connection.status : "本地终端待命"}</span>
          {connection && (
            <>
              <span className="summary-divider" aria-hidden="true" />
              <code>{connection.detail}</code>
            </>
          )}
        </div>
        <button
          type="button"
          className="window-control"
          onClick={() => invoke("minimize")}
          aria-label="最小化"
          title="最小化"
        >
          <svg viewBox="0 0 10 10" aria-hidden="true"><path d="M2 5.5h6" /></svg>
        </button>
        <button
          type="button"
          className="window-control"
          onClick={() => invoke("toggleMaximize")}
          aria-label={maximized ? "向下还原" : "最大化"}
          title={maximized ? "向下还原" : "最大化"}
        >
          {maximized ? (
            <svg viewBox="0 0 10 10" aria-hidden="true">
              <rect x="1.5" y="3.5" width="5" height="5" />
              <path d="M3.5 3.5V1.5h5v5h-2" />
            </svg>
          ) : (
            <svg viewBox="0 0 10 10" aria-hidden="true"><rect x="1.5" y="1.5" width="7" height="7" /></svg>
          )}
        </button>
        <button
          type="button"
          className="window-control close"
          onClick={() => invoke("close")}
          aria-label="关闭"
          title="关闭"
        >
          <svg viewBox="0 0 10 10" aria-hidden="true"><path d="m1.5 1.5 7 7m0-7-7 7" /></svg>
        </button>
      </div>
    </header>
  );
}
