/* UI settings store (F1.4) — theme, color theme, language, sidebar collapse.
 * Persisted to localStorage; applies data-theme/data-color-theme to <html>.
 */
import { create } from "zustand";
import { setUiLanguage, type UiLanguage } from "../lib/i18n";

const LS_KEY = "cbm-ui-settings-v1";

export type ThemeMode = "light" | "dark";
export type ColorTheme = "emerald" | "indigo";

interface UiSettingsState {
  theme: ThemeMode;
  colorTheme: ColorTheme;
  language: UiLanguage;
  sidebarCollapsed: boolean;
  setTheme: (t: ThemeMode) => void;
  toggleTheme: () => void;
  setColorTheme: (c: ColorTheme) => void;
  setLanguage: (l: UiLanguage) => void;
  toggleSidebar: () => void;
}

function load(): Partial<UiSettingsState> {
  try {
    return JSON.parse(localStorage.getItem(LS_KEY) ?? "{}");
  } catch {
    return {};
  }
}

function persist(s: Pick<UiSettingsState, "theme" | "colorTheme" | "language" | "sidebarCollapsed">) {
  localStorage.setItem(LS_KEY, JSON.stringify(s));
}

/** Apply the current theme attributes to <html>. Call on every change. */
export function applyTheme(theme: ThemeMode, colorTheme: ColorTheme) {
  const root = document.documentElement;
  root.dataset.theme = theme;
  root.dataset.colorTheme = colorTheme;
  root.style.colorScheme = theme;
}

function init() {
  const saved = load();
  const theme = saved.theme ?? "dark";
  const colorTheme = saved.colorTheme ?? "emerald";
  applyTheme(theme, colorTheme);
  return { theme, colorTheme, language: saved.language ?? "zh", sidebarCollapsed: false };
}

export const useUiSettings = create<UiSettingsState>((set, get) => {
  const initial = init();
  return {
    ...initial,
    setTheme: (t) => {
      applyTheme(t, get().colorTheme);
      const s = { theme: t, colorTheme: get().colorTheme, language: get().language, sidebarCollapsed: get().sidebarCollapsed };
      persist(s);
      set({ theme: t });
    },
    toggleTheme: () => get().setTheme(get().theme === "dark" ? "light" : "dark"),
    setColorTheme: (c) => {
      applyTheme(get().theme, c);
      const s = { theme: get().theme, colorTheme: c, language: get().language, sidebarCollapsed: get().sidebarCollapsed };
      persist(s);
      set({ colorTheme: c });
    },
    setLanguage: (l) => {
      setUiLanguage(l);
      const s = { theme: get().theme, colorTheme: get().colorTheme, language: l, sidebarCollapsed: get().sidebarCollapsed };
      persist(s);
      set({ language: l });
    },
    toggleSidebar: () => set({ sidebarCollapsed: !get().sidebarCollapsed }),
  };
});
