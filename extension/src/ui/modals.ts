import {
  checkForUpdate,
  checkHealth,
  clearBackendCache,
  fetchLogs,
  getBackendBaseUrl,
  getCandidatePreviewUrl,
  getProxySettings,
  listCustomTracks,
  listExcludedTracks,
  listOverrides,
  refreshDatabase,
  removeCustomTrack,
  removeExcludedTrack,
  removeTrackOverride,
  resetBackendBaseUrl,
  ScCandidate,
  searchCandidates,
  setBackendBaseUrl,
  setProxySettings,
  testProxySettings,
} from "../api";
import { TrackInfo, UncensorPlayer } from "../player";

function createModalDialog(id: string, titleText: string): {
  dialog: HTMLDialogElement;
  body: HTMLDivElement;
  close: () => void;
} {
  const existing = document.getElementById(id);
  if (existing instanceof HTMLDialogElement) {
    existing.close();
    existing.remove();
  }

  const dialog = document.createElement("dialog");
  dialog.id = id;
  dialog.className = "uncensor-dialog";
  dialog.setAttribute("closedby", "any");
  const titleId = `${id}-title`;
  dialog.setAttribute("aria-labelledby", titleId);

  const header = document.createElement("div");
  header.className = "uncensor-dlg-header";

  const heading = document.createElement("h1");
  heading.id = titleId;
  heading.className = "uncensor-dlg-title";
  heading.textContent = titleText;

  const closeBtn = document.createElement("button");
  closeBtn.type = "button";
  closeBtn.className = "uncensor-dlg-close";
  closeBtn.setAttribute("aria-label", "Закрыть");
  closeBtn.textContent = "×";
  closeBtn.addEventListener("click", () => dialog.close("close-button"));

  header.appendChild(heading);
  header.appendChild(closeBtn);

  const body = document.createElement("div");
  body.className = "uncensor-dlg-body";

  dialog.appendChild(header);
  dialog.appendChild(body);
  document.body.appendChild(dialog);

  // Fallback light-dismiss when HTMLDialogElement.closedBy is unsupported
  if (!("closedBy" in HTMLDialogElement.prototype)) {
    const isOutside = (e: PointerEvent): boolean => {
      const r = dialog.getBoundingClientRect();
      return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
    };
    let pressedOutside = false;
    dialog.addEventListener("pointerdown", (e) => {
      pressedOutside = isOutside(e);
    });
    dialog.addEventListener("pointerup", (e) => {
      if (pressedOutside && isOutside(e)) {
        dialog.close("backdrop");
      }
    });
  }

  dialog.addEventListener("close", () => {
    dialog.returnValue = "";
    dialog.remove();
  });

  dialog.showModal();
  return {
    dialog,
    body,
    close: () => dialog.close("programmatic"),
  };
}

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 Б";
  if (bytes < 1024) return `${bytes} Б`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} КБ`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} МБ`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} ГБ`;
}

function formatDurationMs(ms?: number | null): string {
  if (!ms || !Number.isFinite(ms) || ms <= 0) return "—";
  const sec = Math.round(ms / 1000);
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

export function openSettingsModal(player: UncensorPlayer): void {
  const { dialog, body } = createModalDialog("uncensor-settings-dialog", "Настройки Spicetify Uncensor");

  const tabsBar = document.createElement("div");
  tabsBar.className = "uncensor-tabs";
  tabsBar.setAttribute("role", "tablist");
  dialog.insertBefore(tabsBar, body);

  type TabId = "general" | "lists" | "cache";
  let activeTab: TabId = "general";

  const tabDefs: Array<{ id: TabId; label: string }> = [
    { id: "general", label: "Основные" },
    { id: "lists", label: "Списки" },
    { id: "cache", label: "Кэш и логи" },
  ];

  const tabButtons = new Map<TabId, HTMLButtonElement>();
  for (const def of tabDefs) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "uncensor-tab";
    btn.setAttribute("role", "tab");
    btn.textContent = def.label;
    btn.setAttribute("aria-selected", def.id === activeTab ? "true" : "false");
    btn.addEventListener("click", () => {
      activeTab = def.id;
      for (const [id, b] of tabButtons) {
        b.setAttribute("aria-selected", id === activeTab ? "true" : "false");
      }
      renderTab();
    });
    tabButtons.set(def.id, btn);
    tabsBar.appendChild(btn);
  }

  const renderTab = () => {
    body.replaceChildren();
    if (activeTab === "general") {
      renderGeneralTab(body, player);
    } else if (activeTab === "lists") {
      void renderListsTab(body, player);
    } else {
      void renderCacheAndLogsTab(body, player);
    }
  };

  renderTab();
}

function renderGeneralTab(container: HTMLElement, player: UncensorPlayer): void {
  const updateBannerSlot = document.createElement("div");
  container.appendChild(updateBannerSlot);

  void checkForUpdate().then((info) => {
    if (!info?.update_available || !info.latest_version || !container.isConnected) return;
    const banner = document.createElement("div");
    banner.className = "uncensor-banner";
    const span = document.createElement("span");
    span.textContent = `Доступно обновление v${info.latest_version} (текущая v${info.current_version})`;
    banner.appendChild(span);
    if (info.release_url) {
      const link = document.createElement("a");
      link.href = info.release_url;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      link.textContent = "Скачать релиз";
      banner.appendChild(link);
    }
    updateBannerSlot.appendChild(banner);
  });

  // Playback toggles
  const playbackSec = document.createElement("div");
  playbackSec.className = "uncensor-section";

  const toggleRow = document.createElement("label");
  toggleRow.className = "uncensor-row";
  const toggleText = document.createElement("div");
  toggleText.innerHTML = `<div class="uncensor-label">Подмена зацензуренных треков</div><div class="uncensor-hint">Глобальное включение или пауза работы плагина</div>`;
  const enabledChk = document.createElement("input");
  enabledChk.type = "checkbox";
  enabledChk.checked = player.isEnabled();
  enabledChk.autofocus = true;
  enabledChk.addEventListener("change", () => player.setEnabled(enabledChk.checked));
  toggleRow.append(toggleText, enabledChk);
  playbackSec.appendChild(toggleRow);

  const badgeRow = document.createElement("label");
  badgeRow.className = "uncensor-row";
  const badgeText = document.createElement("div");
  badgeText.innerHTML = `<div class="uncensor-label">Метки [U] в плейлистах</div><div class="uncensor-hint">Подсвечивать треки из базы цензуры в списках</div>`;
  const badgeChk = document.createElement("input");
  badgeChk.type = "checkbox";
  badgeChk.checked = player.getShowPlaylistBadges();
  badgeChk.addEventListener("change", () => player.setShowPlaylistBadges(badgeChk.checked));
  badgeRow.append(badgeText, badgeChk);
  playbackSec.appendChild(badgeRow);

  container.appendChild(playbackSec);

  // Gain offset slider
  const gainSec = document.createElement("div");
  gainSec.className = "uncensor-section";

  const gainHeader = document.createElement("div");
  gainHeader.className = "uncensor-row";
  const gainTitle = document.createElement("div");
  gainTitle.innerHTML = `<div class="uncensor-label">Сдвиг громкости подмены</div><div class="uncensor-hint">Дополнительная поправка поверх нормализации Spotify LUFS</div>`;
  const gainValueBadge = document.createElement("span");
  gainValueBadge.className = "uncensor-label";
  const fmtDb = (v: number) => `${v > 0 ? "+" : ""}${v.toFixed(1)} dB`;
  gainValueBadge.textContent = fmtDb(player.getGainOffsetDb());
  gainHeader.append(gainTitle, gainValueBadge);

  const sliderRow = document.createElement("div");
  sliderRow.className = "uncensor-row";
  const slider = document.createElement("input");
  slider.type = "range";
  slider.min = "-12";
  slider.max = "12";
  slider.step = "0.5";
  slider.value = String(player.getGainOffsetDb());
  slider.style.flex = "1";
  slider.addEventListener("input", () => {
    const val = player.setGainOffsetDb(Number.parseFloat(slider.value));
    gainValueBadge.textContent = fmtDb(val);
  });

  const resetGainBtn = document.createElement("button");
  resetGainBtn.type = "button";
  resetGainBtn.className = "uncensor-btn uncensor-btn-secondary";
  resetGainBtn.textContent = "Сбросить (0 dB)";
  resetGainBtn.addEventListener("click", () => {
    const val = player.setGainOffsetDb(0);
    slider.value = String(val);
    gainValueBadge.textContent = fmtDb(val);
  });
  sliderRow.append(slider, resetGainBtn);
  gainSec.append(gainHeader, sliderRow);
  container.appendChild(gainSec);

  // Backend URL
  const netSec = document.createElement("div");
  netSec.className = "uncensor-section";
  const netTitle = document.createElement("div");
  netTitle.innerHTML = `<div class="uncensor-label">Адрес локального бэкенда</div><div class="uncensor-hint">По умолчанию http://127.0.0.1:18492</div>`;
  const urlRow = document.createElement("div");
  urlRow.className = "uncensor-row";
  const urlInput = document.createElement("input");
  urlInput.type = "url";
  urlInput.className = "uncensor-input";
  urlInput.value = getBackendBaseUrl();

  const saveUrlBtn = document.createElement("button");
  saveUrlBtn.type = "button";
  saveUrlBtn.className = "uncensor-btn";
  saveUrlBtn.textContent = "Применить";

  const resetUrlBtn = document.createElement("button");
  resetUrlBtn.type = "button";
  resetUrlBtn.className = "uncensor-btn uncensor-btn-secondary";
  resetUrlBtn.textContent = "Сброс";

  const urlStatus = document.createElement("div");
  urlStatus.className = "uncensor-hint";

  saveUrlBtn.addEventListener("click", () => {
    void (async () => {
      try {
        setBackendBaseUrl(urlInput.value);
        const ok = await player.onBackendConfigUpdated();
        urlStatus.textContent = ok
          ? "Подключено к бэкенду."
          : "URL сохранён, но сервер не отвечает.";
      } catch (err) {
        urlStatus.textContent = err instanceof Error ? err.message : String(err);
      }
    })();
  });

  resetUrlBtn.addEventListener("click", () => {
    void (async () => {
      urlInput.value = resetBackendBaseUrl();
      const ok = await player.onBackendConfigUpdated();
      urlStatus.textContent = ok ? "Восстановлен адрес по умолчанию." : "Сервер не отвечает.";
    })();
  });

  urlRow.append(urlInput, saveUrlBtn, resetUrlBtn);
  netSec.append(netTitle, urlRow, urlStatus);
  container.appendChild(netSec);

  // Outbound Proxy (HTTP / HTTPS / SOCKS5)
  const proxySec = document.createElement("div");
  proxySec.className = "uncensor-section";
  const proxyTitle = document.createElement("div");
  proxyTitle.innerHTML =
    `<div class="uncensor-label">Прокси для запросов (HTTP / SOCKS5)</div>` +
    `<div class="uncensor-hint">Например: socks5://127.0.0.1:1080, http://127.0.0.1:8080 или socks5://user:pass@host:port</div>`;

  const proxyRow = document.createElement("div");
  proxyRow.className = "uncensor-row";

  const proxyInput = document.createElement("input");
  proxyInput.type = "text";
  proxyInput.className = "uncensor-input";
  proxyInput.placeholder = "socks5://127.0.0.1:1080 или http://127.0.0.1:8080";
  proxyInput.autocomplete = "off";
  proxyInput.spellcheck = false;

  const saveProxyBtn = document.createElement("button");
  saveProxyBtn.type = "button";
  saveProxyBtn.className = "uncensor-btn";
  saveProxyBtn.textContent = "Сохранить";

  const testProxyBtn = document.createElement("button");
  testProxyBtn.type = "button";
  testProxyBtn.className = "uncensor-btn uncensor-btn-secondary";
  testProxyBtn.textContent = "Проверить";

  const clearProxyBtn = document.createElement("button");
  clearProxyBtn.type = "button";
  clearProxyBtn.className = "uncensor-btn uncensor-btn-danger";
  clearProxyBtn.textContent = "Отключить";

  const proxyStatus = document.createElement("div");
  proxyStatus.className = "uncensor-hint";
  proxyStatus.textContent = "Загрузка настроек прокси...";

  const setProxyBusy = (busy: boolean) => {
    saveProxyBtn.disabled = busy;
    testProxyBtn.disabled = busy;
    clearProxyBtn.disabled = busy;
  };

  void getProxySettings()
    .then((res) => {
      if (!container.isConnected) return;
      proxyInput.value = res.proxy ?? "";
      proxyStatus.textContent = res.proxy
        ? `Активен прокси: ${res.proxy}`
        : "Прокси отключён (прямое подключение).";
    })
    .catch(() => {
      if (!container.isConnected) return;
      proxyStatus.textContent = "Не удалось получить настройки прокси от бэкенда.";
    });

  saveProxyBtn.addEventListener("click", () => {
    setProxyBusy(true);
    const val = proxyInput.value.trim();
    void setProxySettings(val.length > 0 ? val : null)
      .then((res) => {
        if (!container.isConnected) return;
        proxyInput.value = res.proxy ?? "";
        proxyStatus.textContent = res.proxy
          ? `Сохранено и применено: ${res.proxy}`
          : "Прокси отключён (прямое подключение).";
        Spicetify.showNotification(
          res.proxy ? `Прокси применён: ${res.proxy}` : "Прокси отключён"
        );
      })
      .catch((err) => {
        if (!container.isConnected) return;
        proxyStatus.textContent = err instanceof Error ? err.message : String(err);
      })
      .finally(() => {
        if (container.isConnected) setProxyBusy(false);
      });
  });

  testProxyBtn.addEventListener("click", () => {
    setProxyBusy(true);
    proxyStatus.textContent = "Проверка подключения к SoundCloud...";
    const val = proxyInput.value.trim();
    void testProxySettings(val.length > 0 ? val : null)
      .then((res) => {
        if (!container.isConnected) return;
        if (res.ok) {
          proxyStatus.textContent = `Подключение успешно (HTTP ${res.status ?? 200}, ${res.latency_ms} мс).`;
        } else {
          proxyStatus.textContent = `Ошибка проверки (${res.latency_ms} мс): ${
            res.error ?? "неизвестная ошибка"
          }`;
        }
      })
      .catch((err) => {
        if (!container.isConnected) return;
        proxyStatus.textContent = err instanceof Error ? err.message : String(err);
      })
      .finally(() => {
        if (container.isConnected) setProxyBusy(false);
      });
  });

  clearProxyBtn.addEventListener("click", () => {
    setProxyBusy(true);
    void setProxySettings(null)
      .then(() => {
        if (!container.isConnected) return;
        proxyInput.value = "";
        proxyStatus.textContent = "Прокси отключён (прямое подключение).";
        Spicetify.showNotification("Прокси отключён");
      })
      .catch((err) => {
        if (!container.isConnected) return;
        proxyStatus.textContent = err instanceof Error ? err.message : String(err);
      })
      .finally(() => {
        if (container.isConnected) setProxyBusy(false);
      });
  });

  proxyRow.append(proxyInput, saveProxyBtn, testProxyBtn, clearProxyBtn);
  proxySec.append(proxyTitle, proxyRow, proxyStatus);
  container.appendChild(proxySec);
}

async function renderListsTab(container: HTMLElement, player: UncensorPlayer): Promise<void> {
  const filterInput = document.createElement("input");
  filterInput.type = "search";
  filterInput.className = "uncensor-input";
  filterInput.placeholder = "Фильтр по артисту или названию...";
  filterInput.autofocus = true;
  container.appendChild(filterInput);

  const listsHolder = document.createElement("div");
  listsHolder.style.display = "flex";
  listsHolder.style.flexDirection = "column";
  listsHolder.style.gap = "12px";
  listsHolder.textContent = "Загрузка списков...";
  container.appendChild(listsHolder);

  try {
    const [custom, excluded, overrides] = await Promise.all([
      listCustomTracks(),
      listExcludedTracks(),
      listOverrides(),
    ]);

    if (!container.isConnected) return;

    const draw = () => {
      const q = filterInput.value.trim().toLowerCase();
      const matchesQuery = (artist: string, title: string) =>
        !q || artist.toLowerCase().includes(q) || title.toLowerCase().includes(q);

      listsHolder.replaceChildren();

      // Custom permanent replacements
      const customSec = document.createElement("div");
      customSec.className = "uncensor-section";
      const filteredCustom = custom.filter((t) => matchesQuery(t.artist, t.title));
      customSec.innerHTML = `<div class="uncensor-label">Постоянная замена (${filteredCustom.length})</div>`;
      const customList = document.createElement("div");
      customList.className = "uncensor-list";
      if (filteredCustom.length === 0) {
        customList.innerHTML = `<div class="uncensor-hint">Список пуст</div>`;
      } else {
        for (const item of filteredCustom) {
          const row = createListItemRow(item.title, item.artist, "Удалить", async () => {
            await removeCustomTrack(item.artist, item.title);
            const idx = custom.indexOf(item);
            if (idx >= 0) custom.splice(idx, 1);
            void player.onListsMutatedFromUi({ artist: item.artist, title: item.title });
            draw();
          });
          customList.appendChild(row);
        }
      }
      customSec.appendChild(customList);
      listsHolder.appendChild(customSec);

      // Excluded tracks
      const exclSec = document.createElement("div");
      exclSec.className = "uncensor-section";
      const filteredExcl = excluded.filter((t) => matchesQuery(t.artist, t.title));
      exclSec.innerHTML = `<div class="uncensor-label">Исключения — никогда не заменять (${filteredExcl.length})</div>`;
      const exclList = document.createElement("div");
      exclList.className = "uncensor-list";
      if (filteredExcl.length === 0) {
        exclList.innerHTML = `<div class="uncensor-hint">Список пуст</div>`;
      } else {
        for (const item of filteredExcl) {
          const row = createListItemRow(item.title, item.artist, "Удалить", async () => {
            await removeExcludedTrack(item.artist, item.title);
            const idx = excluded.indexOf(item);
            if (idx >= 0) excluded.splice(idx, 1);
            void player.onListsMutatedFromUi({ artist: item.artist, title: item.title });
            draw();
          });
          exclList.appendChild(row);
        }
      }
      exclSec.appendChild(exclList);
      listsHolder.appendChild(exclSec);

      // Overrides
      const ovrSec = document.createElement("div");
      ovrSec.className = "uncensor-section";
      const filteredOvr = overrides.filter((t) => matchesQuery(t.artist, t.title));
      ovrSec.innerHTML = `<div class="uncensor-label">Привязанные версии SoundCloud (${filteredOvr.length})</div>`;
      const ovrList = document.createElement("div");
      ovrList.className = "uncensor-list";
      if (filteredOvr.length === 0) {
        ovrList.innerHTML = `<div class="uncensor-hint">Нет привязанных версий</div>`;
      } else {
        for (const item of filteredOvr) {
          const row = createListItemRow(
            `${item.artist} — ${item.title}`,
            item.sc_title ? `${item.sc_title} (${item.soundcloud_url})` : item.soundcloud_url,
            "Сбросить",
            async () => {
              await removeTrackOverride(item.artist, item.title);
              const idx = overrides.indexOf(item);
              if (idx >= 0) overrides.splice(idx, 1);
              void player.onListsMutatedFromUi({ artist: item.artist, title: item.title });
              draw();
            }
          );
          ovrList.appendChild(row);
        }
      }
      ovrSec.appendChild(ovrList);
      listsHolder.appendChild(ovrSec);
    };

    filterInput.addEventListener("input", draw);
    draw();
  } catch (err) {
    if (!container.isConnected) return;
    listsHolder.textContent = `Не удалось загрузить списки: ${
      err instanceof Error ? err.message : String(err)
    }`;
  }
}

function createListItemRow(
  title: string,
  sub: string,
  btnLabel: string,
  onRemove: () => Promise<void>
): HTMLElement {
  const row = document.createElement("div");
  row.className = "uncensor-list-item";

  const meta = document.createElement("div");
  meta.className = "uncensor-list-meta";
  const tEl = document.createElement("div");
  tEl.className = "uncensor-list-title";
  tEl.textContent = title;
  const sEl = document.createElement("div");
  sEl.className = "uncensor-list-sub";
  sEl.textContent = sub;
  meta.append(tEl, sEl);

  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "uncensor-btn uncensor-btn-danger";
  btn.textContent = btnLabel;
  btn.addEventListener("click", () => {
    btn.disabled = true;
    void onRemove().catch((err) => {
      btn.disabled = false;
      Spicetify.showNotification(err instanceof Error ? err.message : String(err), true);
    });
  });

  row.append(meta, btn);
  return row;
}

async function renderCacheAndLogsTab(container: HTMLElement, player: UncensorPlayer): Promise<void> {
  const statsSec = document.createElement("div");
  statsSec.className = "uncensor-section";
  const statsInfo = document.createElement("div");
  statsInfo.className = "uncensor-hint";
  statsInfo.textContent = "Загрузка статистики...";

  const actionsRow = document.createElement("div");
  actionsRow.className = "uncensor-row";

  const refreshDbBtn = document.createElement("button");
  refreshDbBtn.type = "button";
  refreshDbBtn.className = "uncensor-btn";
  refreshDbBtn.textContent = "Обновить базу FckCensorData";

  const clearCacheBtn = document.createElement("button");
  clearCacheBtn.type = "button";
  clearCacheBtn.className = "uncensor-btn uncensor-btn-danger";
  clearCacheBtn.textContent = "Очистить кэш аудио";

  actionsRow.append(refreshDbBtn, clearCacheBtn);
  statsSec.append(statsInfo, actionsRow);
  container.appendChild(statsSec);

  const logsSec = document.createElement("div");
  logsSec.className = "uncensor-section";
  const logsHeader = document.createElement("div");
  logsHeader.className = "uncensor-row";
  const logsTitle = document.createElement("div");
  logsTitle.className = "uncensor-label";
  logsTitle.textContent = "Логи бэкенда";
  const reloadLogsBtn = document.createElement("button");
  reloadLogsBtn.type = "button";
  reloadLogsBtn.className = "uncensor-btn uncensor-btn-secondary";
  reloadLogsBtn.textContent = "Обновить логи";
  logsHeader.append(logsTitle, reloadLogsBtn);

  const logBox = document.createElement("pre");
  logBox.className = "uncensor-log-box";
  logBox.textContent = "Загрузка...";
  logsSec.append(logsHeader, logBox);
  container.appendChild(logsSec);

  const loadStats = async () => {
    const h = await checkHealth();
    if (!container.isConnected) return;
    if (!h) {
      statsInfo.textContent = "Бэкенд недоступен.";
      return;
    }
    const updatedStr = h.last_db_refresh_unix
      ? new Date(h.last_db_refresh_unix * 1000).toLocaleString()
      : "—";
    const ramStr = h.cache
      ? `${formatBytes(h.cache.ram_bytes)} / ${formatBytes(h.cache.ram_max_bytes)} (${h.cache.ram_tracks} треков)`
      : "—";
    const diskStr = h.cache
      ? h.cache.disk_max_bytes > 0
        ? `${formatBytes(h.cache.disk_bytes)} / ${formatBytes(h.cache.disk_max_bytes)} (${h.cache.disk_tracks} треков)`
        : "выключен"
      : "—";
    statsInfo.innerHTML =
      `Версия бэкенда: <b>v${h.version ?? "?"}</b> · Треков в базе: <b>${h.tracks_count}</b> (обновлено: ${updatedStr})<br>` +
      `RAM-кэш: <b>${ramStr}</b> · Диск-кэш: <b>${diskStr}</b>`;
  };

  const loadLogs = async () => {
    try {
      const res = await fetchLogs(150);
      if (!container.isConnected) return;
      logsTitle.textContent = `Логи бэкенда (${res.path})`;
      logBox.textContent = res.lines.length > 0 ? res.lines.join("\n") : "(лог пуст)";
      logBox.scrollTop = logBox.scrollHeight;
    } catch {
      if (container.isConnected) {
        logBox.textContent = "Не удалось прочитать логи.";
      }
    }
  };

  refreshDbBtn.addEventListener("click", () => {
    refreshDbBtn.disabled = true;
    void (async () => {
      try {
        const res = await refreshDatabase();
        player.notifyListsChanged();
        Spicetify.showNotification(`База обновлена: ${res.tracks_count} треков`);
        await loadStats();
      } catch (err) {
        Spicetify.showNotification(err instanceof Error ? err.message : String(err), true);
      } finally {
        refreshDbBtn.disabled = false;
      }
    })();
  });

  clearCacheBtn.addEventListener("click", () => {
    clearCacheBtn.disabled = true;
    void (async () => {
      try {
        await clearBackendCache();
        player.onCacheClearedFromUi();
        Spicetify.showNotification("Кэш аудио очищен");
        await loadStats();
      } catch (err) {
        Spicetify.showNotification(err instanceof Error ? err.message : String(err), true);
      } finally {
        clearCacheBtn.disabled = false;
      }
    })();
  });

  reloadLogsBtn.addEventListener("click", () => {
    void loadLogs();
  });

  await Promise.all([loadStats(), loadLogs()]);
}

export function openVersionPickerModal(player: UncensorPlayer, track: TrackInfo): void {
  const { dialog, body, close } = createModalDialog(
    "uncensor-picker-dialog",
    `Выбор версии: ${track.artist} — ${track.title}`
  );

  const previewAudio = new Audio();
  previewAudio.preload = "none";
  let previewingUrl: string | null = null;
  let activePreviewBtn: HTMLButtonElement | null = null;
  let pausedPlayerForPreview = false;
  let pickedVersion = false;

  const stopPreview = (resumeIfPaused = true) => {
    previewAudio.pause();
    previewAudio.removeAttribute("src");
    previewAudio.load();
    if (activePreviewBtn) {
      activePreviewBtn.textContent = "▶ Прослушать";
      activePreviewBtn = null;
    }
    previewingUrl = null;
    if (resumeIfPaused && pausedPlayerForPreview && !pickedVersion) {
      pausedPlayerForPreview = false;
      try {
        Spicetify.Player.play();
      } catch {
        // ignore
      }
    }
  };

  previewAudio.onended = () => stopPreview(true);
  previewAudio.onerror = () => {
    if (previewingUrl === null) return;
    stopPreview(true);
    Spicetify.showNotification("Не удалось загрузить превью", true);
  };

  dialog.addEventListener("close", () => stopPreview(true));

  const infoHint = document.createElement("div");
  infoHint.className = "uncensor-hint";
  infoHint.textContent = `Длительность в Spotify: ${formatDurationMs(track.durationMs)}`;
  body.appendChild(infoHint);

  // Manual URL override section
  const manualSec = document.createElement("div");
  manualSec.className = "uncensor-section";
  manualSec.innerHTML = `<div class="uncensor-label">Прямая ссылка SoundCloud</div>`;
  const manualRow = document.createElement("div");
  manualRow.className = "uncensor-row";

  const urlInput = document.createElement("input");
  urlInput.type = "url";
  urlInput.className = "uncensor-input";
  urlInput.placeholder = "https://soundcloud.com/artist/track";
  urlInput.autofocus = true;

  const saveUrlBtn = document.createElement("button");
  saveUrlBtn.type = "button";
  saveUrlBtn.className = "uncensor-btn";
  saveUrlBtn.textContent = "Привязать";

  const resetBtn = document.createElement("button");
  resetBtn.type = "button";
  resetBtn.className = "uncensor-btn uncensor-btn-secondary";
  resetBtn.textContent = "Автопоиск";

  manualRow.append(urlInput, saveUrlBtn, resetBtn);
  manualSec.appendChild(manualRow);
  body.appendChild(manualSec);

  saveUrlBtn.addEventListener("click", () => {
    const url = urlInput.value.trim();
    if (!url) return;
    pickedVersion = true;
    stopPreview(false);
    saveUrlBtn.disabled = true;
    void player
      .applyTrackOverride(track, { soundcloud_url: url })
      .then(() => close())
      .catch((err) => {
        pickedVersion = false;
        saveUrlBtn.disabled = false;
        Spicetify.showNotification(err instanceof Error ? err.message : String(err), true);
      });
  });

  resetBtn.addEventListener("click", () => {
    pickedVersion = true;
    stopPreview(false);
    resetBtn.disabled = true;
    void player
      .clearTrackOverride(track)
      .then(() => close())
      .catch((err) => {
        pickedVersion = false;
        resetBtn.disabled = false;
        Spicetify.showNotification(err instanceof Error ? err.message : String(err), true);
      });
  });

  // Candidate search results
  const candSec = document.createElement("div");
  candSec.className = "uncensor-section";
  candSec.innerHTML = `<div class="uncensor-label">Найденные варианты на SoundCloud</div>`;
  const candList = document.createElement("div");
  candList.className = "uncensor-list";
  candList.style.maxHeight = "300px";
  candList.textContent = "Поиск на SoundCloud...";
  candSec.appendChild(candList);
  body.appendChild(candSec);

  const renderCandidate = (c: ScCandidate) => {
    const row = document.createElement("div");
    row.className = "uncensor-list-item";

    const meta = document.createElement("div");
    meta.className = "uncensor-list-meta";
    const tags: string[] = [];
    if (c.is_exact) tags.push("Точное");
    if (c.has_uncensored_tag) tags.push("Uncensored");
    if (c.snipped) tags.push("⚠ Превью 30с");
    const diffStr =
      typeof c.duration_diff_ms === "number"
        ? ` (${c.duration_diff_ms >= 0 ? "+" : ""}${Math.round(c.duration_diff_ms / 1000)}с)`
        : "";

    const tEl = document.createElement("div");
    tEl.className = "uncensor-list-title";
    tEl.textContent = c.title;
    const sEl = document.createElement("div");
    sEl.className = "uncensor-list-sub";
    sEl.textContent = `${c.uploader} · ${formatDurationMs(c.duration_ms)}${diffStr} · ${c.playback_count.toLocaleString()} просл.${
      tags.length > 0 ? ` · ${tags.join(", ")}` : ""
    }`;
    meta.append(tEl, sEl);

    const previewBtn = document.createElement("button");
    previewBtn.type = "button";
    previewBtn.className = "uncensor-btn uncensor-btn-secondary";
    previewBtn.textContent = "▶ Прослушать";
    previewBtn.addEventListener("click", () => {
      if (previewingUrl === c.permalink_url) {
        stopPreview(true);
        return;
      }
      stopPreview(false);
      if (!pausedPlayerForPreview && Spicetify.Player.isPlaying()) {
        pausedPlayerForPreview = true;
        try {
          Spicetify.Player.pause();
        } catch {
          // ignore
        }
      }
      previewingUrl = c.permalink_url;
      activePreviewBtn = previewBtn;
      previewBtn.textContent = "■ Стоп";
      previewAudio.src = getCandidatePreviewUrl(c.permalink_url);
      void previewAudio.play().catch(() => {
        stopPreview(true);
      });
    });

    const pickBtn = document.createElement("button");
    pickBtn.type = "button";
    pickBtn.className = "uncensor-btn";
    pickBtn.textContent = "Выбрать";
    pickBtn.addEventListener("click", () => {
      pickedVersion = true;
      stopPreview(false);
      pickBtn.disabled = true;
      void player
        .applyTrackOverride(track, {
          soundcloud_url: c.permalink_url,
          sc_title: c.title,
          sc_artist: c.uploader,
        })
        .then(() => close())
        .catch((err) => {
          pickedVersion = false;
          pickBtn.disabled = false;
          Spicetify.showNotification(err instanceof Error ? err.message : String(err), true);
        });
    });

    row.append(meta, previewBtn, pickBtn);
    return row;
  };

  void searchCandidates(track.artist, track.title, track.durationMs)
    .then((list) => {
      if (!dialog.isConnected) return;
      candList.replaceChildren();
      if (list.length === 0) {
        candList.innerHTML = `<div class="uncensor-hint">Подходящие треки без DRM не найдены — вы можете вставить ссылку вручную выше.</div>`;
        return;
      }
      for (const item of list) {
        candList.appendChild(renderCandidate(item));
      }
    })
    .catch((err) => {
      if (!dialog.isConnected) return;
      candList.textContent = `Ошибка поиска: ${err instanceof Error ? err.message : String(err)}`;
    });
}
