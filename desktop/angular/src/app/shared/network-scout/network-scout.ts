import { ChangeDetectionStrategy, ChangeDetectorRef, Component, DestroyRef, OnInit, TrackByFunction, inject } from "@angular/core";
import { takeUntilDestroyed } from "@angular/core/rxjs-interop";
import { AppProfile, AppProfileService, BoolSetting, Condition, ConfigService, ExpertiseLevel, IProfileStats, Netquery, Pin, PortapiService, SPNService, deepClone, getAppSetting, setAppSetting } from "@safing/portmaster-api";
import { SfngDialogService } from "@safing/ui";
import { Subject, catchError, combineLatest, debounceTime, filter, finalize, interval, of, retry, startWith, switchMap, take } from "rxjs";
import { UIStateService } from "src/app/services";
import { ActionIndicatorService } from "../action-indicator";
import { fadeInListAnimation } from "../animations";
import { ExportConfig, ExportDialogComponent } from "../config/export-dialog/export-dialog.component";
import { ImportConfig, ImportDialogComponent } from "../config/import-dialog/import-dialog.component";
import { EditProfileDialog } from "../edit-profile-dialog/edit-profile-dialog";
import { ExpertiseService } from './../expertise/expertise.service';

interface _Pin extends Pin {
  count: number;
}

interface _Profile extends IProfileStats {
  exitPins: _Pin[];
  showMore: boolean;
  expanded: boolean;
  PresentationPath: string;
  Created: number;
  LastEdited: number;
  isBlocked: boolean;
  internal: boolean;
  appProfile?: AppProfile;
}

export enum SortTypes {
  static = 'Static',
  recentlyConnected = 'Recently Connected',
  dateAdded = 'Date Added',
  aToZ = "A-Z",
  zToA = "Z-A",
  totalConnections = "Total Connections",
  connectionsDenied = "Denied Connections",
  connectionsAllowed = "Allowed Connections",
  spnIdentities = "Xray Identities",
  bytesSent = "Bytes Sent",
  bytesReceived = "Bytes Received",
  totalBytes = "Total Bytes"
}

const bandwidthSorts: SortTypes[] = [
  SortTypes.bytesReceived,
  SortTypes.bytesSent,
  SortTypes.totalBytes
];

const SORT_DESC_KEY = 'pm.ns.sortDesc.v1';

@Component({
  selector: 'app-network-scout',
  templateUrl: './network-scout.html',
  styleUrls: ['./network-scout.scss'],
  changeDetection: ChangeDetectionStrategy.OnPush,
  animations: [
    fadeInListAnimation,
  ]
})
export class NetworkScoutComponent implements OnInit {
  private destroyRef = inject(DestroyRef);
  private readonly profileService = inject(AppProfileService);
  private readonly portapi = inject(PortapiService);
  private readonly dialog = inject(SfngDialogService);
  private readonly actionIndicator = inject(ActionIndicatorService);

  sortTypes = [
    SortTypes.static,
    SortTypes.recentlyConnected,
    SortTypes.dateAdded,
    SortTypes.aToZ,
    SortTypes.zToA,
    SortTypes.totalConnections,
    SortTypes.connectionsDenied,
    SortTypes.connectionsAllowed,
    SortTypes.spnIdentities
  ];

  readonly sortMethods = new Map<SortTypes, (a: _Profile, b: _Profile) => number>([
    [SortTypes.recentlyConnected, (a, b) => {
      const aActive = a.countAliveConnections > 0 ? 1 : 0;
      const bActive = b.countAliveConnections > 0 ? 1 : 0;
      if (aActive !== bActive) return bActive - aActive;
      const aActivity = a.size > 0 ? 1 : 0;
      const bActivity = b.size > 0 ? 1 : 0;
      if (aActivity !== bActivity) return bActivity - aActivity;
      const leDiff = (b.LastEdited || 0) - (a.LastEdited || 0);
      if (leDiff !== 0) return leDiff;
      return (b.size - a.size) || a.Name.localeCompare(b.Name);
    }],
    [SortTypes.dateAdded, (a, b) => ((b.Created || 0) - (a.Created || 0)) || a.Name.localeCompare(b.Name)],
    [SortTypes.aToZ, (a, b) => a.Name.localeCompare(b.Name)],
    [SortTypes.zToA, (a, b) => b.Name.localeCompare(a.Name)],
    [SortTypes.totalConnections, (a, b) => (b.countAllowed + b.countUnpermitted) - (a.countAllowed + a.countUnpermitted)],
    [SortTypes.connectionsAllowed, (a, b) => b.countAllowed - a.countAllowed],
    [SortTypes.connectionsDenied, (a, b) => b.countUnpermitted - a.countUnpermitted],
    [SortTypes.spnIdentities, (a, b) => b.identities.length - a.identities.length],
    [SortTypes.bytesReceived, (a, b) => b.bytes_received - a.bytes_received],
    [SortTypes.bytesSent, (a, b) => b.bytes_sent - a.bytes_sent],
    [SortTypes.totalBytes, (a, b) => (b.bytes_received + b.bytes_sent) - (a.bytes_received + a.bytes_sent)]
  ]);

  /** The current sort order */
  sortOrder: SortTypes = SortTypes.static;

  /** Reverse sort direction */
  sortDescending = false;

  get isByteSortOrder() {
    return bandwidthSorts.includes(this.sortOrder);
  }

  /** Used to trigger a debounced search from the template */
  triggerSearch = new Subject<string>();

  /** The current search term as entered in the input[type="text"] */
  searchTerm = '';

  /** A list of all active and registered profiles without search applied */
  allProfiles: _Profile[] = [];

  /** Defines if new elements should be expanded or collapsed */
  expandCollapseState: 'expand' | 'collapse' = 'expand';

  /** Whether or not the SPN is enabled */
  spnEnabled = false;

  /** Whether the user manually clicked expand/collapse all. */
  private hasUserChangedState = false;

  /**
   * A list of profiles that are currently displayed.
   */
  profiles: _Profile[] = [];

  /** TrackByFunction for the profiles. */
  trackProfile: TrackByFunction<_Profile> = (_, profile) => profile.ID;

  /** TrackByFunction for the exit pins */
  trackPin: TrackByFunction<_Pin> = (_, pin) => pin.ID;

  constructor(
    private netquery: Netquery,
    private spn: SPNService,
    private configService: ConfigService,
    private stateService: UIStateService,
    private expertise: ExpertiseService,
    private cdr: ChangeDetectorRef,
  ) {
    try {
      this.sortDescending = localStorage.getItem(SORT_DESC_KEY) === '1';
    } catch {
      this.sortDescending = false;
    }
  }

  sortLabel(sortMethod: SortTypes): string {
    if (sortMethod === SortTypes.static) {
      return 'Active First';
    }
    return sortMethod;
  }

  toggleSortDirection(): void {
    this.sortDescending = !this.sortDescending;
    try {
      localStorage.setItem(SORT_DESC_KEY, this.sortDescending ? '1' : '0');
    } catch {
      // ignore storage errors
    }
    this.searchProfiles(this.searchTerm);
    this.cdr.markForCheck();
  }

  searchProfiles(term: string) {
    term = term.trim();

    if (term === '') {
      this.profiles = [
        ...this.allProfiles
      ];

      this.sortProfiles(this.profiles);

      return;
    }

    const lowerCaseTerm = term.toLocaleLowerCase();
    this.profiles = this.allProfiles.filter(p => {
      if (p.ID.toLocaleLowerCase().includes(lowerCaseTerm)) {
        return true;
      }

      if (p.Name.toLocaleLowerCase().includes(lowerCaseTerm)) {
        return true;
      }

      if (p.PresentationPath?.toLocaleLowerCase().includes(lowerCaseTerm)) {
        return true;
      }

      if (p.exitPins.some(pin => pin.Name.toLocaleLowerCase().includes(lowerCaseTerm))) {
        return true;
      }

      return false;
    });

    this.sortProfiles(this.profiles);
  }

  sortProfiles(profiles: _Profile[]) {
    const method = this.sortMethods.get(this.sortOrder);
    if (!method) {
      if (this.sortDescending) {
        profiles.reverse();
      }
      this.cdr.markForCheck();
      return;
    }

    profiles.sort((a, b) => {
      const res = method(a, b);
      return this.sortDescending ? -res : res;
    });

    this.cdr.markForCheck();
  }

  updateSortOrder(newOrder: SortTypes) {
    this.sortOrder = newOrder;
    this.searchProfiles(this.searchTerm);

    this.stateService.set('netscoutSortOrder', newOrder)
      .subscribe({
        error: err => {
          console.error(err);
        }
      });
  }

  toggleAppBlock(profile: _Profile, event: MouseEvent): void {
    event.stopPropagation();
    event.preventDefault();

    const load$ = profile.appProfile
      ? of(profile.appProfile)
      : this.profileService.getAppProfile(profile.ID);

    load$.pipe(
      take(1),
      switchMap(app => {
        const next = deepClone(app);
        if (!next.Config) {
          next.Config = {};
        }
        const currentlyBlocked =
          getAppSetting<boolean>(next.Config, 'filter/blockInternet') === true ||
          getAppSetting<string>(next.Config, 'filter/defaultAction') === 'block';

        if (currentlyBlocked) {
          setAppSetting(next.Config, 'filter/blockInternet', false);
          if (getAppSetting<string>(next.Config, 'filter/defaultAction') === 'block') {
            setAppSetting(next.Config, 'filter/defaultAction', 'permit');
          }
        } else {
          setAppSetting(next.Config, 'filter/blockInternet', true);
        }
        profile.isBlocked = !currentlyBlocked;
        this.cdr.markForCheck();
        return this.profileService.saveProfile(next);
      })
    ).subscribe({
      error: err => {
        this.actionIndicator.error('Failed to update app access', this.actionIndicator.getErrorMessgae(err));
      }
    });
  }

  createProfile(): void {
    this.dialog.create(EditProfileDialog, {
      backdrop: true,
      autoclose: false,
    });
  }

  importProfile(): void {
    const importConfig: ImportConfig = {
      type: 'profile',
      key: '',
    };
    this.dialog.create(ImportDialogComponent, {
      data: importConfig,
      autoclose: false,
      backdrop: 'light',
    });
  }

  exportAllProfiles(): void {
    const first = this.allProfiles.find(p => p.appProfile && !p.internal);
    if (!first) {
      this.actionIndicator.info('No local profiles to export');
      return;
    }
    this.portapi.exportProfile(first.ID).subscribe({
      next: exportBlob => {
        const exportConfig: ExportConfig = {
          type: 'profile',
          content: exportBlob,
        };
        this.dialog.create(ExportDialogComponent, {
          data: exportConfig,
          autoclose: false,
          backdrop: true,
        });
      },
      error: err => {
        this.actionIndicator.error('Failed to export profile', this.actionIndicator.getErrorMessgae(err));
      }
    });
  }

  expandAll() {
    this.expandCollapseState = 'expand';
    this.allProfiles.forEach(profile => profile.expanded = profile.identities.length > 0);
    this.searchProfiles(this.searchTerm);
    this.hasUserChangedState = true;

    this.cdr.markForCheck();
  }

  collapseAll() {
    this.expandCollapseState = 'collapse';
    this.allProfiles.forEach(profile => profile.expanded = false);
    this.searchProfiles(this.searchTerm);
    this.hasUserChangedState = true;

    this.cdr.markForCheck();
  }

  ngOnInit(): void {
    this.stateService.uiState()
      .pipe(take(1))
      .subscribe(state => {
        this.sortOrder = state.netscoutSortOrder;

        this.searchProfiles(this.searchTerm);
      });

    this.configService.watch<BoolSetting>('spn/enable')
      .pipe(
        takeUntilDestroyed(this.destroyRef),
      )
      .subscribe(enabled => {
        if (!this.hasUserChangedState) {
          this.expandCollapseState = enabled ? 'expand' : 'collapse';
        }

        this.spnEnabled = enabled;
        this.cdr.markForCheck();
      });

    let updateInProgress = false;

    combineLatest([
      combineLatest([
        interval(5000)
          .pipe(
            filter(() => !updateInProgress)
          ),
        this.expertise.change,
      ])
        .pipe(
          startWith(-1),
          switchMap(() => {
            const query: Condition = {};
            if (this.expertise.currentLevel !== ExpertiseLevel.Developer) {
              query["internal"] = { $eq: false };
            }

            updateInProgress = true;

            return this.netquery.getProfileStats(query)
              .pipe(
                catchError(() => of([] as IProfileStats[])),
                finalize(() => updateInProgress = false)
              );
          }),
          retry({ delay: 5000 })
        ),

      this.profileService.watchProfiles()
        .pipe(
          catchError(() => of([] as AppProfile[])),
          startWith([] as AppProfile[])
        ),

      this.spn.watchPins()
        .pipe(
          debounceTime(100),
          startWith([]),
        ),

      this.triggerSearch
        .pipe(
          debounceTime(100),
          startWith(''),
        ),
    ])
      .pipe(
        takeUntilDestroyed(this.destroyRef),
      )
      .subscribe(([res, registeredProfiles, pins, searchTerm]) => {
        const pinLookupMap = new Map<string, Pin>();
        pins.forEach(p => pinLookupMap.set(p.ID, p));

        const profileLookupMap = new Map<string, _Profile>();
        this.allProfiles.forEach(p => profileLookupMap.set(p.ID, p));

        const statsById = new Map<string, IProfileStats>();
        (res || []).forEach(s => statsById.set(s.ID, s));

        const isDev = this.expertise.currentLevel === ExpertiseLevel.Developer;
        const merged: _Profile[] = [];
        const seenIds = new Set<string>();

        const buildExitPins = (s?: IProfileStats): _Pin[] => {
          if (!s) return [];
          return s.identities
            .map(ident => {
              const pin = pinLookupMap.get(ident.exit_node);
              if (!pin) return null;
              return { count: ident.count, ...pin };
            })
            .filter((pin): pin is _Pin => !!pin);
        };

        for (const app of (registeredProfiles || [])) {
          if (!app || !app.ID || (app.Source as string) === 'special' || app.ID === 'global-config') {
            continue;
          }
          if (app.Internal && !isDev) {
            continue;
          }
          const scopedId = `${app.Source}/${app.ID}`;
          seenIds.add(scopedId);

          const stats = statsById.get(scopedId) || statsById.get(app.ID);
          const existing = profileLookupMap.get(scopedId);
          const isBlocked =
            getAppSetting<boolean>(app.Config, 'filter/blockInternet') === true ||
            getAppSetting<string>(app.Config, 'filter/defaultAction') === 'block';

          merged.push({
            ID: scopedId,
            Name: app.Name || app.PresentationPath || app.ID,
            size: stats?.size ?? 0,
            empty: stats?.empty ?? true,
            identities: stats?.identities ?? [],
            countAllowed: stats?.countAllowed ?? 0,
            countUnpermitted: stats?.countUnpermitted ?? 0,
            countAliveConnections: stats?.countAliveConnections ?? 0,
            bytes_sent: stats?.bytes_sent ?? 0,
            bytes_received: stats?.bytes_received ?? 0,
            exitPins: buildExitPins(stats),
            showMore: existing?.showMore ?? false,
            expanded: existing?.expanded ?? (this.expandCollapseState === 'expand' && (stats?.identities?.length ?? 0) > 1),
            PresentationPath: app.PresentationPath || app.LinkedPath || '',
            Created: app.Created || 0,
            LastEdited: app.LastEdited || 0,
            isBlocked,
            internal: !!app.Internal,
            appProfile: app,
          });
        }

        // Preserve any stats entries not yet in registeredProfiles
        for (const s of (res || [])) {
          if (seenIds.has(s.ID)) continue;
          const existing = profileLookupMap.get(s.ID);
          merged.push({
            ...s,
            exitPins: buildExitPins(s),
            showMore: existing?.showMore ?? false,
            expanded: existing?.expanded ?? (this.expandCollapseState === 'expand' && s.identities.length > 1),
            PresentationPath: existing?.PresentationPath || '',
            Created: existing?.Created || 0,
            LastEdited: existing?.LastEdited || 0,
            isBlocked: existing?.isBlocked || false,
            internal: false,
            appProfile: existing?.appProfile,
          });
        }

        // Default static order places active apps first
        merged.sort((a, b) => {
          const aLive = a.size > 0 ? 1 : 0;
          const bLive = b.size > 0 ? 1 : 0;
          if (aLive !== bLive) return bLive - aLive;
          if (a.size !== b.size) return b.size - a.size;
          return a.Name.localeCompare(b.Name);
        });

        this.allProfiles = merged;
        this.searchProfiles(searchTerm);

        if (this.profiles.some(p => p.bytes_received > 0 || p.bytes_sent > 0)) {
          if (!this.sortTypes.includes(SortTypes.bytesReceived)) {
            this.sortTypes.push(...bandwidthSorts);
          }

          this.sortTypes = [...this.sortTypes];
        } else {
          this.sortTypes = this.sortTypes.filter(type => !bandwidthSorts.includes(type));
        }

        this.cdr.markForCheck();
      });
  }
}
