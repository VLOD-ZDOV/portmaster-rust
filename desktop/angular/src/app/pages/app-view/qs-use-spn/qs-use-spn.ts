import { ChangeDetectionStrategy, ChangeDetectorRef, Component, DestroyRef, EventEmitter, Input, OnChanges, OnInit, Output, SimpleChanges, inject } from "@angular/core";
import { takeUntilDestroyed } from "@angular/core/rxjs-interop";
import { BoolSetting, ConfigService, Setting, getActualValue } from "@safing/portmaster-api";
import { of } from "rxjs";
import { catchError } from "rxjs/operators";
import { SaveSettingEvent } from "src/app/shared/config/generic-setting/generic-setting";
import { XrayNode, XrayService } from "src/app/shared/xray";

const interferingSettingsWhenOn: string[] = []

export type RoutingMode = 'default' | 'vpn' | 'direct';

@Component({
  selector: 'app-qs-use-spn',
  templateUrl: './qs-use-spn.html',
  changeDetection: ChangeDetectionStrategy.OnPush
})
export class QuickSettingUseSPNButtonComponent implements OnInit, OnChanges {
  private destroyRef = inject(DestroyRef);

  @Input()
  canUse = true;

  @Input()
  settings: Setting[] = [];

  @Output()
  save = new EventEmitter<SaveSettingEvent>();

  currentValue = false;
  defaultValue = false;
  mode: RoutingMode = 'default';
  selectedNodeId = '';
  xrayNodes: XrayNode[] = [];

  interferingSettings: Setting[] = [];

  /* Whether or not Xray VPN is currently disabled. null means we don't know yet ... */
  spnDisabled: boolean | null = null;

  constructor(
    private configService: ConfigService,
    private xrayService: XrayService,
    private cdr: ChangeDetectorRef
  ) { }

  ngOnChanges(changes: SimpleChanges): void {
    if ('settings' in changes) {
      this.currentValue = false;
      this.defaultValue = false;
      this.mode = 'default';
      this.selectedNodeId = '';

      const useSpnSetting = this.settings.find(s => s.Key === 'spn/use') as (BoolSetting | undefined);
      if (useSpnSetting) {
        this.defaultValue = !!(useSpnSetting.GlobalDefault ?? useSpnSetting.DefaultValue);
        this.currentValue = getActualValue(useSpnSetting);
        if (useSpnSetting.Value !== undefined && useSpnSetting.Value !== null) {
          this.mode = useSpnSetting.Value ? 'vpn' : 'direct';
        } else {
          this.mode = 'default';
        }
        this.updateInterfering();
      }
      const nodeSetting = this.settings.find(s => s.Key === 'spn/xrayNodeId');
      if (nodeSetting && typeof nodeSetting.Value === 'string') {
        this.selectedNodeId = nodeSetting.Value.trim();
      }
    }
  }

  setMode(mode: RoutingMode) {
    if (mode === 'default') {
      this.save.next({
        isDefault: true,
        key: 'spn/use',
        value: this.defaultValue,
      });
    } else {
      this.save.next({
        isDefault: false,
        key: 'spn/use',
        value: mode === 'vpn',
      });
    }
  }

  setNode(nodeId: string) {
    const trimmed = (nodeId || '').trim();
    this.selectedNodeId = trimmed;
    this.save.next({
      isDefault: !trimmed,
      key: 'spn/xrayNodeId',
      value: trimmed,
    });
  }

  ngOnInit() {
    this.configService.watch<BoolSetting>('spn/enable')
      .pipe(takeUntilDestroyed(this.destroyRef))
      .subscribe(value => {
        this.spnDisabled = !value;
        this.cdr.markForCheck();
        this.updateInterfering();
      })
    this.xrayService.nodes$
      .pipe(catchError(() => of([] as XrayNode[])), takeUntilDestroyed(this.destroyRef))
      .subscribe(nodes => {
        this.xrayNodes = Array.isArray(nodes) ? nodes : [];
        this.cdr.markForCheck();
      });
  }

  private updateInterfering() {
    this.interferingSettings = [];

    // only "enabled" state has interfering settings
    // only show if we already know if the SPN module is enabled
    if (!this.currentValue || this.spnDisabled !== false) {
      return
    }

    // create a lookup map for setting key to setting
    const lm = new Map<string, Setting>();
    this.settings.forEach(s => lm.set(s.Key, s))


    this.interferingSettings = interferingSettingsWhenOn
      .map(key => lm.get(key))
      .filter(setting => {
        if (!setting) {
          return false;
        }
        const value = getActualValue(setting);
        if (Array.isArray(value)) {
          return value.length > 0;
        }

        return !!value;
      }) as Setting[];
  }
}
