import { DOCUMENT } from '@angular/common';
import { Inject, Injectable } from '@angular/core';
import { BehaviorSubject } from 'rxjs';
import { distinctUntilChanged, map } from 'rxjs/operators';

export type UiThemeId =
  | 'default-dark'
  | 'one-dark'
  | 'dracula'
  | 'tokyo-night'
  | 'nord'
  | 'monokai'
  | 'light-plus'
  | 'github-light'
  | 'solarized-light';

export interface UiThemeOption {
  id: UiThemeId;
  label: string;
  isLight: boolean;
}

export const UI_THEMES: UiThemeOption[] = [
  { id: 'default-dark', label: 'Default Dark', isLight: false },
  { id: 'one-dark', label: 'One Dark Pro', isLight: false },
  { id: 'dracula', label: 'Dracula', isLight: false },
  { id: 'tokyo-night', label: 'Tokyo Night', isLight: false },
  { id: 'nord', label: 'Nord', isLight: false },
  { id: 'monokai', label: 'Monokai', isLight: false },
  { id: 'light-plus', label: 'VSCode Light+', isLight: true },
  { id: 'github-light', label: 'GitHub Light', isLight: true },
  { id: 'solarized-light', label: 'Solarized Light', isLight: true },
];

export const ALLOWED_ENTRIES_PER_PAGE = [15, 25, 50, 100, 200] as const;

export interface UiPreferences {
  theme: UiThemeId;
  disableGraphs: boolean;
  entriesPerPage: number;
  sidebarWidth: number;
  customCss: string;
}

const STORAGE_KEY = 'pm.ui.prefs.v1';
const CUSTOM_STYLE_ID = 'pm-custom-css';

const DEFAULT_PREFS: UiPreferences = {
  theme: 'default-dark',
  disableGraphs: false,
  entriesPerPage: 25,
  sidebarWidth: 340,
  customCss: '',
};

@Injectable({ providedIn: 'root' })
export class UiPreferencesService {
  private readonly prefs$ = new BehaviorSubject<UiPreferences>(this.load());

  readonly preferences$ = this.prefs$.asObservable();
  readonly theme$ = this.prefs$.pipe(map(p => p.theme), distinctUntilChanged());
  readonly disableGraphs$ = this.prefs$.pipe(map(p => p.disableGraphs), distinctUntilChanged());
  readonly entriesPerPage$ = this.prefs$.pipe(map(p => p.entriesPerPage), distinctUntilChanged());
  readonly sidebarWidth$ = this.prefs$.pipe(map(p => p.sidebarWidth), distinctUntilChanged());
  readonly customCss$ = this.prefs$.pipe(map(p => p.customCss), distinctUntilChanged());

  constructor(@Inject(DOCUMENT) private readonly document: Document) {
    this.applyDom(this.prefs$.value);
  }

  get snapshot(): UiPreferences {
    return this.prefs$.value;
  }

  get theme(): UiThemeId {
    return this.prefs$.value.theme;
  }

  get disableGraphs(): boolean {
    return this.prefs$.value.disableGraphs;
  }

  get entriesPerPage(): number {
    return this.prefs$.value.entriesPerPage;
  }

  get sidebarWidth(): number {
    return this.prefs$.value.sidebarWidth;
  }

  get customCss(): string {
    return this.prefs$.value.customCss;
  }

  setTheme(theme: UiThemeId): void {
    if (!UI_THEMES.some(t => t.id === theme)) {
      theme = 'default-dark';
    }
    this.update({ theme });
  }

  setDisableGraphs(disableGraphs: boolean): void {
    this.update({ disableGraphs: !!disableGraphs });
  }

  setEntriesPerPage(entriesPerPage: number): void {
    const num = Number(entriesPerPage);
    const clamped = Number.isFinite(num) && num >= 5 && num <= 500 ? Math.round(num) : 25;
    this.update({ entriesPerPage: clamped });
  }

  setSidebarWidth(width: number): void {
    const clamped = Math.max(260, Math.min(600, Math.round(Number(width) || 340)));
    this.update({ sidebarWidth: clamped });
  }

  setCustomCss(customCss: string): void {
    this.update({ customCss: customCss ?? '' });
  }

  private update(patch: Partial<UiPreferences>): void {
    const next: UiPreferences = { ...this.prefs$.value, ...patch };
    this.prefs$.next(next);
    this.persist(next);
    this.applyDom(next);
  }

  private load(): UiPreferences {
    try {
      const raw = localStorage.getItem(STORAGE_KEY);
      if (!raw) {
        return { ...DEFAULT_PREFS };
      }
      const parsed = JSON.parse(raw) as Partial<UiPreferences>;
      const theme = UI_THEMES.some(t => t.id === parsed.theme)
        ? (parsed.theme as UiThemeId)
        : DEFAULT_PREFS.theme;
      const entries = Number(parsed.entriesPerPage);
      const sidebar = Number(parsed.sidebarWidth);
      return {
        theme,
        disableGraphs: typeof parsed.disableGraphs === 'boolean' ? parsed.disableGraphs : DEFAULT_PREFS.disableGraphs,
        entriesPerPage: Number.isFinite(entries) && entries >= 5 && entries <= 500 ? Math.round(entries) : DEFAULT_PREFS.entriesPerPage,
        sidebarWidth: Number.isFinite(sidebar) ? Math.max(260, Math.min(600, Math.round(sidebar))) : DEFAULT_PREFS.sidebarWidth,
        customCss: typeof parsed.customCss === 'string' ? parsed.customCss : DEFAULT_PREFS.customCss,
      };
    } catch {
      return { ...DEFAULT_PREFS };
    }
  }

  private persist(prefs: UiPreferences): void {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(prefs));
    } catch {
      // Ignore storage quota errors.
    }
  }

  private applyDom(prefs: UiPreferences): void {
    const root = this.document?.documentElement;
    if (!root) {
      return;
    }
    const themeMeta = UI_THEMES.find(t => t.id === prefs.theme) ?? UI_THEMES[0];
    if (prefs.theme === 'default-dark') {
      root.removeAttribute('data-theme');
    } else {
      root.setAttribute('data-theme', prefs.theme);
    }
    root.style.colorScheme = themeMeta.isLight ? 'light' : 'dark';

    const head = this.document.head;
    if (!head) {
      return;
    }
    let styleEl = this.document.getElementById(CUSTOM_STYLE_ID) as HTMLStyleElement | null;
    if (!prefs.customCss.trim()) {
      if (styleEl) {
        styleEl.textContent = '';
      }
      return;
    }
    if (!styleEl) {
      styleEl = this.document.createElement('style');
      styleEl.id = CUSTOM_STYLE_ID;
      head.appendChild(styleEl);
    }
    styleEl.textContent = prefs.customCss;
  }
}
