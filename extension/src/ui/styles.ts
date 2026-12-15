const UI_STYLE_ID = "spicetify-uncensor-ui-style";

export function injectUiStyles(): void {
  if (document.getElementById(UI_STYLE_ID)) return;
  const style = document.createElement("style");
  style.id = UI_STYLE_ID;
  style.textContent = `
    .uncensor-np-badge {
      display: inline-flex;
      align-items: center;
      gap: 5px;
      margin-left: 8px;
      padding: 2px 8px;
      border-radius: 999px;
      border: 1px solid rgba(255, 255, 255, 0.14);
      background: rgba(29, 185, 84, 0.16);
      color: #1ed760;
      font-size: 10px;
      font-weight: 700;
      letter-spacing: 0.04em;
      line-height: 1.4;
      cursor: pointer;
      white-space: nowrap;
      flex-shrink: 0;
      transition: transform 120ms ease, background 120ms ease, border-color 120ms ease;
    }
    .uncensor-np-badge:hover {
      transform: translateY(-0.5px);
      background: rgba(29, 185, 84, 0.25);
    }
    .uncensor-np-badge[data-state="bypassed"] {
      background: rgba(255, 255, 255, 0.08);
      color: var(--spice-subtext, #b3b3b3);
      border-color: rgba(255, 255, 255, 0.16);
    }
    .uncensor-np-badge[data-state="offline"] {
      background: rgba(245, 158, 11, 0.16);
      color: #fbbf24;
      border-color: rgba(245, 158, 11, 0.35);
    }
    .uncensor-np-badge[hidden] {
      display: none !important;
    }
    .uncensor-np-dot {
      width: 6px;
      height: 6px;
      border-radius: 50%;
      background: currentColor;
    }

    .uncensor-row-badge {
      display: inline-flex;
      align-items: center;
      justify-content: center;
      margin-left: 6px;
      padding: 1px 5px;
      border-radius: 4px;
      font-size: 9px;
      font-weight: 700;
      letter-spacing: 0.04em;
      line-height: 1.3;
      color: #1ed760;
      background: rgba(29, 185, 84, 0.14);
      border: 1px solid rgba(29, 185, 84, 0.35);
      vertical-align: middle;
      flex-shrink: 0;
      user-select: none;
    }

    dialog.uncensor-dialog {
      border: 1px solid rgba(255, 255, 255, 0.12);
      border-radius: 12px;
      padding: 0;
      width: min(680px, calc(100vw - 32px));
      max-height: min(84vh, 760px);
      background: var(--spice-card, #1e1e1e);
      color: var(--spice-text, #ffffff);
      box-shadow: 0 24px 64px rgba(0, 0, 0, 0.65);
      overflow: hidden;
      font-family: inherit;
    }
    dialog.uncensor-dialog[open] {
      display: flex;
      flex-direction: column;
    }
    dialog.uncensor-dialog:modal {
      overscroll-behavior: contain;
    }
    dialog.uncensor-dialog::backdrop {
      overflow: hidden;
      overscroll-behavior: contain;
      background: rgba(0, 0, 0, 0.65);
      backdrop-filter: blur(3px);
    }

    .uncensor-dlg-header {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 12px;
      padding: 16px 20px;
      border-bottom: 1px solid rgba(255, 255, 255, 0.08);
    }
    .uncensor-dlg-title {
      margin: 0;
      font-size: 18px;
      font-weight: 700;
      color: var(--spice-text, #ffffff);
    }
    .uncensor-dlg-close {
      background: transparent;
      border: none;
      color: var(--spice-subtext, #b3b3b3);
      width: 32px;
      height: 32px;
      border-radius: 50%;
      cursor: pointer;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      font-size: 18px;
      line-height: 1;
    }
    .uncensor-dlg-close:hover {
      background: rgba(255, 255, 255, 0.1);
      color: var(--spice-text, #ffffff);
    }

    .uncensor-tabs {
      display: flex;
      gap: 6px;
      padding: 10px 20px 0;
      border-bottom: 1px solid rgba(255, 255, 255, 0.08);
    }
    .uncensor-tab {
      background: transparent;
      border: none;
      border-bottom: 2px solid transparent;
      color: var(--spice-subtext, #b3b3b3);
      padding: 8px 12px 10px;
      font-size: 13px;
      font-weight: 600;
      cursor: pointer;
    }
    .uncensor-tab[aria-selected="true"] {
      color: var(--spice-text, #ffffff);
      border-bottom-color: var(--spice-button, #1db954);
    }

    .uncensor-dlg-body {
      padding: 16px 20px 20px;
      overflow-y: auto;
      display: flex;
      flex-direction: column;
      gap: 14px;
    }

    .uncensor-section {
      background: rgba(255, 255, 255, 0.04);
      border: 1px solid rgba(255, 255, 255, 0.07);
      border-radius: 8px;
      padding: 12px 14px;
      display: flex;
      flex-direction: column;
      gap: 10px;
    }
    .uncensor-row {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 12px;
      flex-wrap: wrap;
    }
    .uncensor-label {
      font-size: 13px;
      font-weight: 600;
      color: var(--spice-text, #ffffff);
    }
    .uncensor-hint {
      font-size: 12px;
      color: var(--spice-subtext, #b3b3b3);
    }

    .uncensor-btn {
      background: var(--spice-button, #1db954);
      color: #000000;
      border: none;
      border-radius: 999px;
      padding: 7px 14px;
      font-size: 12px;
      font-weight: 700;
      cursor: pointer;
      white-space: nowrap;
    }
    .uncensor-btn:hover {
      filter: brightness(1.08);
    }
    .uncensor-btn:disabled {
      opacity: 0.5;
      cursor: default;
    }
    .uncensor-btn-secondary {
      background: rgba(255, 255, 255, 0.1);
      color: var(--spice-text, #ffffff);
    }
    .uncensor-btn-danger {
      background: rgba(239, 68, 68, 0.2);
      color: #fca5a5;
    }

    .uncensor-input {
      flex: 1;
      min-width: 180px;
      background: rgba(0, 0, 0, 0.28);
      color: var(--spice-text, #ffffff);
      border: 1px solid rgba(255, 255, 255, 0.16);
      border-radius: 6px;
      padding: 7px 10px;
      font-size: 13px;
      font-family: inherit;
    }
    .uncensor-input:focus {
      outline: 2px solid var(--spice-button, #1db954);
      outline-offset: 1px;
    }

    .uncensor-list {
      display: flex;
      flex-direction: column;
      gap: 6px;
      max-height: 220px;
      overflow-y: auto;
    }
    .uncensor-list-item {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 10px;
      padding: 8px 10px;
      border-radius: 6px;
      background: rgba(255, 255, 255, 0.04);
      font-size: 12px;
    }
    .uncensor-list-meta {
      min-width: 0;
      flex: 1;
      display: flex;
      flex-direction: column;
      gap: 2px;
    }
    .uncensor-list-title {
      font-weight: 600;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .uncensor-list-sub {
      color: var(--spice-subtext, #b3b3b3);
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }

    .uncensor-log-box {
      background: rgba(0, 0, 0, 0.4);
      border: 1px solid rgba(255, 255, 255, 0.1);
      border-radius: 6px;
      padding: 10px;
      font-family: Consolas, ui-monospace, monospace;
      font-size: 11px;
      line-height: 1.45;
      max-height: 260px;
      overflow: auto;
      white-space: pre-wrap;
      word-break: break-word;
      color: #d4d4d8;
      margin: 0;
    }

    .uncensor-banner {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 10px;
      padding: 10px 12px;
      border-radius: 8px;
      background: rgba(29, 185, 84, 0.15);
      border: 1px solid rgba(29, 185, 84, 0.4);
      font-size: 12px;
    }
    .uncensor-banner a {
      color: #1ed760;
      font-weight: 700;
      text-decoration: underline;
    }
  `;
  document.head.appendChild(style);
}
